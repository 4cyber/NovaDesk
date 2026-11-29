# Da committare

Lavoro fatto ma non ancora committato. Ogni push su `main` compila e pubblica una Release, quindi le correzioni si raccolgono qui (anche per più giorni) e si committano tutte insieme. Dopo il push questa lista si svuota: il riassunto finisce nel messaggio di commit e in `PROJECT_STATUS.md`.

Per ogni voce: cosa cambia, file toccati, come è stato verificato e cosa resta da provare.

- **Dialogo richiesta di accesso** (`client/src/components/AccessRequestDialog.tsx`): `autoFocus` spostato su "Rifiuta" e pulsante "Accetta" disattivato per 2 s dall'apertura con conto alla rovescia visibile (`Accetta (2 s)` → `Accetta`); da provare a mano l'arrivo di una richiesta mentre si digita.
- **Richieste di accesso senza furto del focus** (`client/src-tauri/src/desktop.rs`): la finestra nascosta nella tray o ridotta a icona viene mostrata senza `set_focus()` forzato usando `request_user_attention(Critical)` (clic sulla tray e riapertura esplicita mantengono il focus); da provare a mano su Linux e Windows con finestra nella tray.
- **Protezione DNS rebinding su `/ws`** (`client/src-tauri/src/server.rs`): `is_allowed_ws_origin` accetta `Host == Origin` solo per IP letterali (v4/v6) o nomi `.local` (test unitari aggiunti); da provare a mano il client web via `http://<IP_LAN>:7860` e `http://<nome>.local:7860`.
- **Regola udev `/dev/uinput` ristretta alla sessione attiva** (`client/src-tauri/resources/60-novadesk-uinput.rules`): `MODE="0666"` sostituito con `MODE="0660", TAG+="uaccess"`; da provare a mano l'input su KDE/Sway o X11 dopo il caricamento della regola udev.
- **Avviso su ID a 9 cifre bloccato in `pkarr`** (`client/src-tauri/src/internet.rs`): `keep_pointer` imposta `short_id_taken` quando un record estraneo ha timestamp `u64::MAX` non superabile, senza segnarlo per errori di rete comuni (test unitario aggiunto); da verificare a mano l'avviso nelle Impostazioni.
- **Scansione cartelle protetta da link simbolici circolari e alberi enormi** (`client/src-tauri/src/transfer.rs`, `localfs.rs`, `server.rs`): `collect` usa `symlink_metadata` saltando i symlink annidati (seguendo solo quelli scelti al primo livello) e si ferma con errore oltre 100.000 voci (test Unix con ciclo di symlink aggiunto); da provare a mano l'invio/scaricamento di cartelle con symlink.
- **Appunti file dell'host ristretti alla cartella di ricezione** (`client/src-tauri/src/transfer.rs`): `fs_paste_set` verifica `clipboard::in_paste_area` su ogni percorso prima di impostare gli appunti dell'host; da provare a mano `Ctrl+V` di file dal viewer verso l'host.
