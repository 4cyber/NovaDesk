import { useEffect, useRef, useState } from 'react';
import type { FC, FormEvent, ReactNode } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { getVersion } from '@tauri-apps/api/app';
import { X, Power, PanelBottomClose, KeyRound, LockKeyhole, Eye, EyeOff, Wifi, ShieldCheck, History, Globe, Copy, Link2, QrCode, Film, FolderLock } from 'lucide-react';
import openh264License from '../assets/openh264-license.txt?raw';
import { Changelog } from './Changelog';
import { AccessEntry, clearAccessLog, describeEntry, formatTime, getAccessLog } from '../accessLog';

interface SettingsProps {
  onClose: () => void;
  onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void;
  /** Called when unattended access is turned on or off. */
  onUnattendedChange: (enabled: boolean) => void;
  /** Opens on the "Novità" section (after an update). */
  focusNews?: boolean;
}

interface SettingsView {
  autostart: boolean;
  start_minimized: boolean;
  close_to_tray: boolean;
  unattended_enabled: boolean;
  lan_visible: boolean;
  tray_available: boolean;
  unattended_strong: boolean;
  allow_access_requests: boolean;
  confirm_every_connection: boolean;
  video_codec: boolean;
  web_client: boolean;
  files_only_read_only: boolean;
  secrets_unreadable?: boolean;
}

/** Internet access (src-tauri/src/internet.rs). */
interface InternetView {
  enabled: boolean;
  relay_url: string | null;
  id: string | null;
  /** Relay the host is reachable through, once online. */
  relay: string | null;
  /** NovaDesk ID that leads here over the Internet too, once published. */
  short_id: string | null;
  /** Someone pointed the NovaDesk ID to another PC meanwhile (put back by the host). */
  short_id_taken?: boolean;
}

/** Windows system service (`service/` in the repo). */
interface SystemServiceView {
  supported: boolean;
  available: boolean;
  installed: boolean;
  running: boolean;
}

const MIN_PASSWORD_LEN = 8;
/** With the system service on (must match settings.rs). */
const MIN_SERVICE_PASSWORD_LEN = 12;

const Switch: FC<{ checked: boolean; disabled?: boolean; onChange: (v: boolean) => void; label: string }> = ({
  checked, disabled, onChange, label
}) => (
  <button
    type="button"
    role="switch"
    aria-checked={checked}
    aria-label={label}
    disabled={disabled}
    className={`switch${checked ? ' on' : ''}`}
    onClick={() => onChange(!checked)}
  >
    <span className="switch-knob" />
  </button>
);

const Row: FC<{ icon: ReactNode; title: string; description: string; children: ReactNode; disabled?: boolean }> = ({
  icon, title, description, children, disabled
}) => (
  <div className={`setting-row${disabled ? ' disabled' : ''}`}>
    <div className="setting-icon">{icon}</div>
    <div className="setting-text">
      <div className="setting-title">{title}</div>
      <div className="setting-desc">{description}</div>
    </div>
    {children}
  </div>
);

export const Settings: FC<SettingsProps> = ({ onClose, onToast, onUnattendedChange, focusNews }) => {
  const [settings, setSettings] = useState<SettingsView | null>(null);
  const [version, setVersion] = useState<string | null>(null);
  const newsRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    getVersion().then(setVersion, () => {});
  }, []);
  // The section exists once the settings are loaded
  useEffect(() => {
    if (focusNews && settings) newsRef.current?.scrollIntoView({ block: 'start' });
  }, [focusNews, !!settings]);
  const [editingPassword, setEditingPassword] = useState(false);
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const [saving, setSaving] = useState(false);
  const [service, setService] = useState<SystemServiceView | null>(null);
  const [serviceBusy, setServiceBusy] = useState(false);
  const [accessLog, setAccessLog] = useState<AccessEntry[] | null>(null);
  const [internet, setInternet] = useState<InternetView | null>(null);
  const [internetBusy, setInternetBusy] = useState(false);
  const [relayDraft, setRelayDraft] = useState('');
  const [relayOpen, setRelayOpen] = useState(false);
  /** Checks made while waiting for the relay: after a few, a relay of one's own is not answering. */
  const [onlineTries, setOnlineTries] = useState(0);
  /** QR code of the Internet link (SVG made by the app itself), when shown. */
  const [qrSvg, setQrSvg] = useState<string | null>(null);
  const [showAllLog, setShowAllLog] = useState(false);

  useEffect(() => {
    invoke<SettingsView>('get_settings')
      .then(setSettings)
      .catch(() => onToast('Impossibile leggere le impostazioni', 'warning'));
    invoke<SystemServiceView>('get_system_service').then(setService).catch(() => {});
    getAccessLog().then(setAccessLog).catch(() => setAccessLog([]));
    invoke<InternetView>('get_internet')
      .then(i => {
        setInternet(i);
        setRelayDraft(i.relay_url ?? '');
      })
      .catch(() => {});
  }, [onToast]);

  const minPasswordLen = service?.installed ? MIN_SERVICE_PASSWORD_LEN : MIN_PASSWORD_LEN;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  const update = async (patch: Partial<SettingsView>) => {
    if (!settings) return;
    const previous = settings;
    setSettings({ ...settings, ...patch });
    try {
      if (patch.autostart !== undefined) {
        await invoke('set_autostart', { enabled: patch.autostart });
      } else {
        await invoke('update_settings', {
          startMinimized: patch.start_minimized,
          closeToTray: patch.close_to_tray,
          lanVisible: patch.lan_visible,
          allowAccessRequests: patch.allow_access_requests,
          confirmEveryConnection: patch.confirm_every_connection,
          videoCodec: patch.video_codec,
          webClient: patch.web_client,
          filesOnlyReadOnly: patch.files_only_read_only,
        });
      }
    } catch (e) {
      setSettings(previous);
      onToast(String(e), 'warning');
    }
  };

  const savePassword = async (e: FormEvent) => {
    e.preventDefault();
    if ([...password].length < minPasswordLen) {
      onToast(`La password deve avere almeno ${minPasswordLen} caratteri`, 'warning');
      return;
    }
    if (password !== confirm) {
      onToast('Le due password non coincidono', 'warning');
      return;
    }
    setSaving(true);
    try {
      await invoke('set_unattended_password', { password });
      const strong = [...password].length >= MIN_SERVICE_PASSWORD_LEN;
      setSettings(s => (s ? { ...s, unattended_enabled: true, unattended_strong: strong } : s));
      onUnattendedChange(true);
      setEditingPassword(false);
      setPassword('');
      setConfirm('');
      onToast('Accesso non presidiato attivo', 'success');
    } catch (err) {
      onToast(String(err), 'warning');
    } finally {
      setSaving(false);
    }
  };

  const removePassword = async () => {
    try {
      await invoke('set_unattended_password', { password: null });
      setSettings(s => (s ? { ...s, unattended_enabled: false, unattended_strong: false } : s));
      onUnattendedChange(false);
      onToast('Accesso non presidiato disattivato', 'info');
    } catch (err) {
      onToast(String(err), 'warning');
    }
  };

  const applyInternet = async (enabled: boolean, relayUrl: string | null) => {
    setInternetBusy(true);
    try {
      const view = await invoke<InternetView>('set_internet', { enabled, relayUrl });
      setInternet(view);
      setRelayDraft(view.relay_url ?? '');
      onToast(enabled ? 'Accesso via Internet attivo' : 'Accesso via Internet disattivato: solo rete locale', enabled ? 'success' : 'info');
    } catch (err) {
      onToast(String(err), 'warning');
    } finally {
      setInternetBusy(false);
    }
  };

  // While going online, ask again until the relay is known and the NovaDesk ID published.
  // Once online, the host retries the ID every 30 s (internet.rs): no point asking every 2 s
  // while n0's ID server is unreachable, for as long as the settings stay open
  useEffect(() => {
    if (!internet?.enabled || (internet.relay && internet.short_id)) {
      setOnlineTries(0);
      return;
    }
    const timer = setTimeout(() => {
      if (!internet.relay) setOnlineTries(n => n + 1);
      invoke<InternetView>('get_internet').then(setInternet).catch(() => {});
    }, internet.relay ? 15000 : 2000);
    return () => clearTimeout(timer);
  }, [internet]);

  const copyText = async (text: string, what: string) => {
    try {
      await navigator.clipboard.writeText(text);
      onToast(`${what} copiato`, 'success');
    } catch {
      onToast('Impossibile copiare', 'warning');
    }
  };

  const toggleQr = async () => {
    if (qrSvg) {
      setQrSvg(null);
      return;
    }
    try {
      setQrSvg(await invoke<string>('internet_qr'));
    } catch (err) {
      onToast(String(err), 'warning');
    }
  };

  const toggleService = async (enabled: boolean) => {
    setServiceBusy(true);
    try {
      setService(await invoke<SystemServiceView>('set_system_service', { enabled }));
      onToast(enabled ? 'Servizio di sistema attivo' : 'Servizio di sistema rimosso', enabled ? 'success' : 'info');
    } catch (err) {
      onToast(String(err), 'warning');
    } finally {
      setServiceBusy(false);
    }
  };

  const serviceDescription = !service
    ? ''
    : !service.available
      ? 'Richiede NovaDesk installato per tutti gli utenti (in Programmi). Reinstallalo con l\'installer.'
      : service.installed && !service.running
        ? 'Installato ma fermo: riattivalo o controllalo in Servizi di Windows.'
        : 'Chi si collega vede e controlla anche la richiesta di amministratore (UAC), la schermata di blocco e le finestre aperte come amministratore; Ctrl+Alt+Canc funziona. '
          + `Serve una password fissa di almeno ${MIN_SERVICE_PASSWORD_LEN} caratteri e la password temporanea vale per una sola sessione. Non funziona alla schermata di accesso dopo un riavvio.`;

  const trayHint = settings && !settings.tray_available
    ? ' Non disponibile: il sistema non mostra icone nella tray.'
    : '';

  return (
    <div className="modal-backdrop" onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="modal" role="dialog" aria-modal="true" aria-labelledby="settings-title">
        <div className="modal-head">
          <h2 id="settings-title">Impostazioni</h2>
          <button className="icon-btn" aria-label="Chiudi" onClick={onClose}>
            <X size={18} />
          </button>
        </div>

        {!settings ? (
          <div className="modal-body muted">Caricamento…</div>
        ) : (
          <div className="modal-body">
            {settings.secrets_unreadable && (
              <p className="form-hint warning-text">
                Windows non riesce ad aprire la password fissa o la chiave dell'ID Internet salvate da NovaDesk
                (succede se la password dell'account è stata reimpostata da un amministratore o se il file viene da
                un altro PC). Sono conservate così come sono; intanto la password fissa non funziona e l'ID Internet
                è provvisorio. Reimposta la password fissa qui sotto per tornare ad usarla.
              </p>
            )}
            <section className="settings-section">
              <h3 className="section-label">Avvio</h3>
              <Row
                icon={<Power size={18} />}
                title="Avvia con il sistema"
                description="NovaDesk parte all'accesso, così questo PC è raggiungibile senza aprirlo a mano."
              >
                <Switch label="Avvia con il sistema" checked={settings.autostart} onChange={v => update({ autostart: v })} />
              </Row>
              <Row
                icon={<PanelBottomClose size={18} />}
                title="All'avvio automatico resta nella tray"
                description={`Non apre la finestra: NovaDesk resta attivo come icona nella tray.${trayHint}`}
                disabled={!settings.autostart || !settings.tray_available}
              >
                <Switch
                  label="All'avvio automatico resta nella tray"
                  checked={settings.start_minimized}
                  disabled={!settings.autostart || !settings.tray_available}
                  onChange={v => update({ start_minimized: v })}
                />
              </Row>
              <Row
                icon={<PanelBottomClose size={18} />}
                title="Chiudendo la finestra resta nella tray"
                description={`Il PC continua ad accettare connessioni; per uscire usa "Esci" dal menu della tray.${trayHint}`}
                disabled={!settings.tray_available}
              >
                <Switch
                  label="Chiudendo la finestra resta nella tray"
                  checked={settings.close_to_tray}
                  disabled={!settings.tray_available}
                  onChange={v => update({ close_to_tray: v })}
                />
              </Row>
            </section>

            <section className="settings-section">
              <h3 className="section-label">Rete</h3>
              <Row
                icon={<Wifi size={18} />}
                title="Visibile nella rete"
                description="Gli altri PC con NovaDesk nella stessa rete vedono questo computer (nome, ID e indirizzo, mai la password)."
              >
                <Switch label="Visibile nella rete" checked={settings.lan_visible} onChange={v => update({ lan_visible: v })} />
              </Row>
              <Row
                icon={<Globe size={18} />}
                title="Client web nel browser"
                description={`Da un telefono o un PC senza app ci si collega aprendo http://indirizzo:porta nel browser. La pagina arriva senza HTTPS: chi controlla la rete potrebbe modificarla e leggere la password scritta lì. Accendilo solo su reti di cui ti fidi; l'app NovaDesk non ha questo problema.`}
              >
                <Switch label="Client web nel browser" checked={settings.web_client} onChange={v => update({ web_client: v })} />
              </Row>
            </section>

            <section className="settings-section">
              <h3 className="section-label">Video</h3>
              <Row
                icon={<Film size={18} />}
                title="Codec video H.264"
                description="Chi si collega a questo PC riceve lo schermo come video: molta meno banda, utile soprattutto via Internet. Al primo uso NovaDesk scarica il codec dal sito di Cisco (circa 1 MB). Spento: immagini JPEG come prima. OpenH264 Video Codec provided by Cisco Systems, Inc."
              >
                <Switch label="Codec video H.264" checked={settings.video_codec} onChange={v => update({ video_codec: v })} />
              </Row>
              <details className="settings-license">
                <summary>Licenza del codec OpenH264</summary>
                <pre>{openh264License}</pre>
              </details>
            </section>

            <section className="settings-section">
              <h3 className="section-label">Richieste di accesso</h3>
              <Row
                icon={<ShieldCheck size={18} />}
                title="Permetti richieste senza password"
                description="Chi non ha la password può chiedere di collegarsi: qui compare Accetta / Rifiuta con un codice di verifica. Chi ha la password entra subito."
              >
                <Switch
                  label="Permetti richieste senza password"
                  checked={settings.allow_access_requests}
                  onChange={v => update({ allow_access_requests: v })}
                />
              </Row>
              <Row
                icon={<FolderLock size={18} />}
                title="Sessioni solo file: solo scaricare"
                description="Chi si collega per i soli file può prendere file da questo PC ma non mandarne né creare cartelle. Una sessione solo file può leggere e scrivere tutti i tuoi file: chi può scriverli potrebbe anche far partire un programma al prossimo accesso."
              >
                <Switch
                  label="Sessioni solo file: solo scaricare"
                  checked={settings.files_only_read_only}
                  onChange={v => update({ files_only_read_only: v })}
                />
              </Row>
              <Row
                icon={<ShieldCheck size={18} />}
                title="Chiedi conferma per ogni connessione"
                description="Anche chi ha la password aspetta che qualcuno davanti a questo PC clicchi Accetta. Con questa opzione l'accesso non presidiato non funziona."
              >
                <Switch
                  label="Chiedi conferma per ogni connessione"
                  checked={settings.confirm_every_connection}
                  onChange={v => update({ confirm_every_connection: v })}
                />
              </Row>
            </section>

            {internet && (
              <section className="settings-section">
                <h3 className="section-label">Accesso via Internet</h3>
                <Row
                  icon={<Globe size={18} />}
                  title="Raggiungibile via Internet"
                  description={internet.enabled
                    ? 'Chi ha l\'ID Internet e la password può collegarsi da qualsiasi rete. La connessione è diretta quando possibile, altrimenti passa da un relay che vede solo dati cifrati.'
                    : 'Spento: questo PC si raggiunge solo dalla rete locale.'}
                >
                  <Switch
                    label="Raggiungibile via Internet"
                    checked={internet.enabled}
                    disabled={internetBusy}
                    onChange={v => applyInternet(v, internet.relay_url)}
                  />
                </Row>
                {internet.enabled && internet.id && (
                  <div className="internet-id">
                    <span className="field-name">ID Internet</span>
                    <div className="internet-id-row">
                      <code className="mono">{internet.id}</code>
                      <button
                        className="icon-btn"
                        title="Copia l'ID Internet"
                        aria-label="Copia l'ID Internet"
                        onClick={() => copyText(internet.id!, 'ID Internet')}
                      >
                        <Copy size={15} />
                      </button>
                    </div>
                    <div className="setting-actions">
                      <button className="btn btn-secondary btn-sm" onClick={() => copyText(`novadesk:${internet.id}`, 'Link')}>
                        <Link2 size={14} /> Copia link
                      </button>
                      <button className="btn btn-secondary btn-sm" onClick={toggleQr}>
                        <QrCode size={14} /> {qrSvg ? 'Nascondi QR' : 'QR code'}
                      </button>
                    </div>
                    {qrSvg && (
                      // Generated by the app (internet.rs), not by the network
                      <div className="internet-qr" dangerouslySetInnerHTML={{ __html: qrSvg }} />
                    )}
                    <p className="form-hint">
                      {internet.relay
                        ? internet.short_id
                          ? `In linea (relay ${new URL(internet.relay).hostname.replace(/\.$/, '')}). Da qualsiasi rete basta l'ID NovaDesk ${internet.short_id.replace(/-/g, ' ')} con la password. L'ID Internet qui sopra fa lo stesso senza passare dal server degli ID di n0: usalo se l'ID breve non viene trovato.`
                          : `In linea (relay ${new URL(internet.relay).hostname.replace(/\.$/, '')}). Comunica l'ID Internet insieme alla password; chi si collega lo incolla nel campo dell'indirizzo. L'ID NovaDesk breve non è ancora pubblicato.`
                        : internet.relay_url && onlineTries >= 5
                          ? `Il relay personale ${internet.relay_url} non risponde: questo PC non è raggiungibile via Internet. Controlla che sia un iroh-relay raggiungibile in https alla radice dell'indirizzo (percorsi /relay e /ping, WebSocket abilitati sul proxy), oppure svuota il campo per tornare ai relay pubblici.`
                          : 'Collegamento a Internet in corso…'}
                    </p>
                    {internet.short_id_taken && (
                      <p className="form-hint warning-text">
                        Qualcuno ha fatto puntare il tuo ID NovaDesk a un altro PC: NovaDesk l'ha riportato qui, ma può succedere di nuovo. Chi conosce le 9 cifre può farlo, per questo via Internet è più sicuro dare l'ID Internet lungo (o il link/QR) e non accettare richieste di accesso che non aspetti.
                      </p>
                    )}
                  </div>
                )}
                {internet.enabled && (
                  relayOpen ? (
                    <form
                      className="password-form"
                      onSubmit={e => {
                        e.preventDefault();
                        void applyInternet(true, relayDraft.trim() || null);
                      }}
                    >
                      <div className="input-group">
                        <label htmlFor="relay-url">Relay personale</label>
                        <input
                          id="relay-url"
                          className="input mono"
                          placeholder="https://relay.esempio.it"
                          value={relayDraft}
                          onChange={e => setRelayDraft(e.target.value)}
                        />
                      </div>
                      <p className="form-hint">
                        Vuoto: relay pubblici e gratuiti di n0. Il relay serve solo quando i due PC non riescono a collegarsi direttamente.
                        Si imposta solo sul PC da raggiungere (chi si collega lo scopre da solo dall'ID). Deve essere un server
                        {' '}<code>iroh-relay</code> in https su un nome o una porta tutti suoi, ad esempio <code>https://relay.esempio.it</code>:
                        un indirizzo con sottocartella (<code>https://esempio.it/iroh</code>) non funziona.
                      </p>
                      <div className="form-actions">
                        <button type="button" className="btn btn-secondary btn-sm" onClick={() => setRelayOpen(false)}>Annulla</button>
                        <button type="submit" className="btn btn-primary btn-sm" disabled={internetBusy}>Salva</button>
                      </div>
                    </form>
                  ) : (
                    <button className="unattended-link" onClick={() => setRelayOpen(true)}>
                      {internet.relay_url ? `Relay personale: ${internet.relay_url}` : 'Usa un relay personale'}
                    </button>
                  )
                )}
              </section>
            )}

            <section className="settings-section">
              <h3 className="section-label">Accesso non presidiato</h3>
              <Row
                icon={settings.unattended_enabled ? <LockKeyhole size={18} /> : <KeyRound size={18} />}
                title={settings.unattended_enabled ? 'Attivo' : 'Non attivo'}
                description={settings.unattended_enabled
                  ? 'Ci si può collegare a questo PC con la password fissa, anche quando non c\'è nessuno davanti. La password temporanea continua a funzionare.'
                  : 'Imposta una password fissa per collegarti a questo PC senza dover leggere ogni volta quella temporanea.'}
              >
                {settings.unattended_enabled && !editingPassword ? (
                  <div className="setting-actions">
                    <button className="btn btn-secondary btn-sm" onClick={() => setEditingPassword(true)}>Cambia</button>
                    <button className="btn btn-danger btn-sm" onClick={removePassword}>Disattiva</button>
                  </div>
                ) : !editingPassword ? (
                  <button className="btn btn-primary btn-sm" onClick={() => setEditingPassword(true)}>Imposta password</button>
                ) : null}
              </Row>

              {editingPassword && (
                <form className="password-form" onSubmit={savePassword}>
                  <div className="input-group">
                    <label htmlFor="unattended-pw">Nuova password</label>
                    <div className="input-with-action">
                      <input
                        id="unattended-pw"
                        className="input"
                        type={showPassword ? 'text' : 'password'}
                        autoComplete="new-password"
                        autoFocus
                        value={password}
                        onChange={e => setPassword(e.target.value)}
                      />
                      <button
                        type="button"
                        className="icon-btn"
                        aria-label={showPassword ? 'Nascondi password' : 'Mostra password'}
                        onClick={() => setShowPassword(v => !v)}
                      >
                        {showPassword ? <EyeOff size={16} /> : <Eye size={16} />}
                      </button>
                    </div>
                  </div>
                  <div className="input-group">
                    <label htmlFor="unattended-pw2">Ripeti la password</label>
                    <div className="input-with-action">
                      <input
                        id="unattended-pw2"
                        className="input"
                        type={showPassword ? 'text' : 'password'}
                        autoComplete="new-password"
                        value={confirm}
                        onChange={e => setConfirm(e.target.value)}
                      />
                      <span className="icon-btn-spacer" />
                    </div>
                  </div>
                  <p className="form-hint">
                    Almeno {minPasswordLen} caratteri{service?.supported && !service.installed
                      ? ` (${MIN_SERVICE_PASSWORD_LEN} per usare il servizio di sistema)` : ''}. Viene salvata solo come hash; dopo 5 tentativi sbagliati
                    un indirizzo viene bloccato per un minuto.
                  </p>
                  <div className="form-actions">
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      onClick={() => { setEditingPassword(false); setPassword(''); setConfirm(''); }}
                    >
                      Annulla
                    </button>
                    <button type="submit" className="btn btn-primary btn-sm" disabled={saving}>
                      {saving ? 'Salvataggio…' : 'Salva password'}
                    </button>
                  </div>
                </form>
              )}
            </section>

            <section className="settings-section">
              <h3 className="section-label">Registro accessi</h3>
              {!accessLog ? null : accessLog.length === 0 ? (
                <p className="form-hint">Nessun accesso registrato.</p>
              ) : (
                <>
                  <ul className="access-log">
                    {(showAllLog ? accessLog : accessLog.slice(0, 8)).map(e => (
                      <li key={e.id} className={`access-entry ${e.outcome}${e.active ? ' active' : ''}`}>
                        <History size={14} />
                        <span className="access-time">{formatTime(e.time)}</span>
                        <span className="mono access-ip">{e.ip}</span>
                        <span className="access-what">{describeEntry(e)}</span>
                      </li>
                    ))}
                  </ul>
                  <div className="setting-actions">
                    {accessLog.length > 8 && (
                      <button className="btn btn-secondary btn-sm" onClick={() => setShowAllLog(v => !v)}>
                        {showAllLog ? 'Mostra meno' : `Mostra tutti (${accessLog.length})`}
                      </button>
                    )}
                    <button
                      className="btn btn-secondary btn-sm"
                      onClick={async () => {
                        try {
                          await clearAccessLog();
                          setAccessLog(await getAccessLog());
                        } catch (err) {
                          onToast(String(err), 'warning');
                        }
                      }}
                    >
                      Svuota
                    </button>
                  </div>
                </>
              )}
            </section>

            {service?.supported && (
              <section className="settings-section">
                <h3 className="section-label">Controllo completo</h3>
                <Row
                  icon={<ShieldCheck size={18} />}
                  title="Servizio di sistema"
                  description={serviceDescription}
                  disabled={!service.available && !service.installed}
                >
                  <Switch
                    label="Servizio di sistema"
                    checked={service.installed}
                    disabled={serviceBusy || (!service.available && !service.installed)}
                    onChange={toggleService}
                  />
                </Row>
                {!service.installed && service.available && !settings.unattended_strong && (
                  <p className="form-hint">
                    Per attivarlo imposta prima una password fissa di almeno {MIN_SERVICE_PASSWORD_LEN} caratteri.
                  </p>
                )}
              </section>
            )}

            <section className="settings-section" ref={newsRef}>
              <h3 className="section-label">Novità{version && version !== '1.0.0' && <> · versione {version}</>}</h3>
              <Changelog current={version} />
            </section>
          </div>
        )}
      </div>
    </div>
  );
};
