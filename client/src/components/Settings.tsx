import { useEffect, useState } from 'react';
import type { FC, FormEvent, ReactNode } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { X, Power, PanelBottomClose, KeyRound, LockKeyhole, Eye, EyeOff, Wifi } from 'lucide-react';

interface SettingsProps {
  onClose: () => void;
  onToast: (msg: string, type?: 'info' | 'success' | 'warning') => void;
  /** Called when unattended access is turned on or off. */
  onUnattendedChange: (enabled: boolean) => void;
}

interface SettingsView {
  autostart: boolean;
  start_minimized: boolean;
  close_to_tray: boolean;
  unattended_enabled: boolean;
  lan_visible: boolean;
  tray_available: boolean;
}

const MIN_PASSWORD_LEN = 8;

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

export const Settings: FC<SettingsProps> = ({ onClose, onToast, onUnattendedChange }) => {
  const [settings, setSettings] = useState<SettingsView | null>(null);
  const [editingPassword, setEditingPassword] = useState(false);
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    invoke<SettingsView>('get_settings')
      .then(setSettings)
      .catch(() => onToast('Impossibile leggere le impostazioni', 'warning'));
  }, [onToast]);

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
        });
      }
    } catch (e) {
      setSettings(previous);
      onToast(String(e), 'warning');
    }
  };

  const savePassword = async (e: FormEvent) => {
    e.preventDefault();
    if (password.length < MIN_PASSWORD_LEN) {
      onToast(`La password deve avere almeno ${MIN_PASSWORD_LEN} caratteri`, 'warning');
      return;
    }
    if (password !== confirm) {
      onToast('Le due password non coincidono', 'warning');
      return;
    }
    setSaving(true);
    try {
      await invoke('set_unattended_password', { password });
      setSettings(s => (s ? { ...s, unattended_enabled: true } : s));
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
      setSettings(s => (s ? { ...s, unattended_enabled: false } : s));
      onUnattendedChange(false);
      onToast('Accesso non presidiato disattivato', 'info');
    } catch (err) {
      onToast(String(err), 'warning');
    }
  };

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
            </section>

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
                    Almeno {MIN_PASSWORD_LEN} caratteri. Viene salvata solo come hash; dopo 5 tentativi sbagliati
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
          </div>
        )}
      </div>
    </div>
  );
};
