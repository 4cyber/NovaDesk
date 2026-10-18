# 🚀 NovaDesk Ultra - Project Status & Roadmap

> **Nota:** Questo documento traccia lo stato di avanzamento, le decisioni architetturali, i problemi noti e la roadmap del progetto NovaDesk. Viene aggiornato ad ogni iterazione per riprendere il lavoro senza perdere il contesto.

---

## 📌 1. Visione del Progetto
Creare una soluzione di controllo remoto ad altissime prestazioni, open-source e gratuita (alternativa ad AnyDesk e RustDesk), con architettura moderna:
- **Client Universale**: Linux, Windows, Android (e Web Browser per accesso rapido da mobile senza app).
- **Host Integrato**: Possibilità per un PC (Linux o Windows) di condividere lo schermo e ricevere comandi.
- **Zero dipendenze esterne**: Unico eseguibile nativo in **Rust + Tauri v2 + React 19**, senza richiedere all'utente finale di installare Python o configurare runtime.

---

## 📦 Release: da dove vengono e come si pubblicano

- **Canale**: il branch `main`. Ogni `git push` su `main` avvia la GitHub Action `.github/workflows/release.yml` (tab *Actions* su GitHub), che compila e pubblica una nuova Release in https://github.com/4cyber/NovaDesk/releases.
- **Cosa viene compilato**: il codice del commit appena pushato. Linux su `ubuntu-22.04` (`.deb`, `.rpm`, `.AppImage`), Windows su `windows-latest` (`.exe` NSIS, `.msi`). Durata indicativa: 15-25 minuti.
- **Versione**: `MAJOR.MINOR` da `client/src-tauri/tauri.conf.json` (campo `"version"`, ora `1.0.0`) + patch = numero di commit su `main` meno uno. Primo commit = `v1.0.0`, poi `v1.0.1`, `v1.0.2`... Per una nuova serie cambia `"version"` (es. `1.1.0` → `v1.1.<n>`).
- **Push che NON creano release**: quelli che toccano solo `*.md`, `LICENSE*` o `.gitignore`.
- **Avvio manuale**: *Actions → Release → Run workflow* (ricompila l'ultimo commit di `main` con la stessa versione).
- **Se la build fallisce**: nessuna release viene pubblicata per quel push; i log sono nella tab *Actions*.

---

## 📍 2. Dove Siamo Arrivati (Stato Attuale)

### ✅ Completato:
1. **Scaffolding e Setup dell'Ambiente**:
   - Installato toolchain Rust (`rustc 1.99.1`, `cargo 1.99.1`).
   - Node.js `v24.22.0` con `npm 11.19.1` tramite `nvm`.
   - Installate dipendenze native Linux (`build-essential`, `pkg-config`, `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`).
2. **Client Desktop Tauri v2 (`client/`)**:
   - Creato progetto con **React 19 + TypeScript + Vite**.
   - Compilazione nativa Linux verificata con successo (`cargo check` e `vite build` a 0 errori).
   - UI in stile **Cyber-Glassmorphism** (tema scuro `#07090e`, glow neon ciano/viola, font Plus Jakarta Sans e JetBrains Mono).
   - Icone integrate con `lucide-react`.
3. **Componenti UI Client**:
   - **`Dashboard.tsx`**:
     - Scheda *Questo Host* (mostra ID NovaDesk, Password, IP locale e stato).
     - Scheda *Controllo Remoto* (form connessione rapida con validazione IP e password).
     - **Rubrica Dispositivi Recenti** (*Address Book* persistente in `localStorage` con memorizzazione automatica delle sessioni e connessione con 1 clic).
   - **`RemoteViewer.tsx`**:
     - Decodifica hardware non bloccante via `createImageBitmap` su `<canvas>`.
     - Streaming WebSocket con controllo di flusso tramite `ack`.
     - Floating HUD: monitor FPS in tempo reale, selettore profilo qualità (*High / Balanced / Fast*), iniezione tasti speciali (`Win`, `Ctrl+Alt+Canc`), toggle fullscreen e disconnessione.
     - Supporto input mouse e touch bidirezionale (modalità *Trackpad virtuale* e *Touch diretto*, tocco prolungato per click destro, scroll a 2 dita).
    - **`Toast.tsx`**: Sistema di notifiche fluttuanti per eventi di connessione ed errori.
4. **Server Host Nativo Integrato in Rust (`client/src-tauri/src/server.rs`)**:
   - Creato server HTTP + WebSocket su porta `7860` con **Axum + Tokio**.
   - Avvio automatico in background non appena l'app Tauri si apre.
   - Generazione dinamica di ID NovaDesk univoco (`XXX-XXX-XXX`) e password di sessione sicura.
   - Rilevamento automatico dell'IP locale sulla scheda di rete.
   - Embedding dell'interfaccia web mobile (`static/index.html`) per consentire a qualsiasi browser (es. smartphone Android/iOS) di accedere via `http://<IP_PC>:7860`.
   - Streaming video WebSocket (`/ws`) ad altissime prestazioni con cattura nativa **XCap (PipeWire/Wayland/Windows DXGI)** e compressione JPEG in-memory.
   - Aggiunta comandi nativi Tauri `get_host_config` e `regenerate_password` per aggiornare istantaneamente la dashboard.

---

## 🔍 3. Diagnosi & Problemi Risolti

### ✅ Risolto: Errore "Impossibile Connettersi" & Backend 100% Rust
- **Cause individuate e corrette**:
  1. **Codifica JPEG (Colore RGBA vs RGB8)**: `xcap` restituisce un buffer RGBA. L'encoder JPEG nativo rifiutava i canali alpha con `UnsupportedError { format: Exact(Jpeg), kind: Color(Rgba8) }`, impedendo l'invio del primo frame e bloccando la sessione. Ora viene effettuata la conversione a RGB8 con ridimensionamento ultra-veloce (`imageops::resize`).
  2. **Disallineamento Route WebSocket**: L'interfaccia web mobile (`static/index.html`) si connetteva a `/ws/session`, mentre il server ascoltava solo su `/ws`. Ora il server Rust gestisce sia `/ws`, sia `/ws/`, sia `/ws/session`.
  3. **Disallineamento ACK Frame**: L'interfaccia web inviava `{ "type": "frame_ack" }` mentre il client Tauri inviava `{ "type": "ack" }`. Ora entrambi gli handshake di acknowledge sono supportati.
  4. **Endpoint Permessi Mancante**: Aggiunto l'handler POST `/api/update_permissions` per gestire i toggle di permessi mouse/tastiera, appunti e trasferimento file.
  5. **Streaming Asincrono Non Bloccante**: La cattura schermo e la codifica JPEG avvengono su un pool di thread dedicato (`tokio::task::spawn_blocking`), garantendo che la lettura degli input WebSocket rimanga fluida a 60+ FPS senza bloccare il runtime.
  6. **Iniezione Input Nativa Completa in Rust**: Implementato il modulo `input.rs` con la libreria nativa `enigo` (supporto cross-platform Linux X11/Wayland e Windows). Supporta movimento assoluto, relativo (touchpad da smartphone), click SX/Centro/DX, scroll rotellina, pressione tasti, tasti speciali (Win, Esc, Tab, Ctrl+Alt+Canc) e inserimento testo.
  7. **Packaging Standalone (.deb e .exe)**: Eliminata qualsiasi dipendenza da Python. Il progetto compila direttamente in eseguibile nativo e pacchetto `.deb` (3.2 MB) pronto per Debian/Ubuntu, e `.exe` per Windows tramite `npm run tauri build`.

---

### ✅ Risolto (18/10/2026): Cursore invisibile e streaming scattoso
- **Cursore**: la sessione Mutter ScreenCast ora usa `cursor-mode=1` (embedded). Nel fallback X11/Windows il cursore viene disegnato sul frame (posizione via `enigo::location()`).
- **Fluidità**: con il cursore nascosto Mutter non generava frame al movimento del mouse. In più il loop rimandava frame duplicati ogni 25ms e gli ACK si accumulavano. Ora: controllo di flusso con max 2 frame "in volo", nessun duplicato, coda GStreamer `leaky` (codifica sempre l'ultimo frame), qualità/scala applicate davvero (riavvio dell'encoder), movimenti del mouse uniti in un messaggio per frame nei client, decodifica "latest-only".
- **Banda**: un frame a piena risoluzione pesa circa 480 KB (~115 Mbit/s a 30 fps). Il default ora è "Bilanciato" (scala 0.75–0.85).
- **Input Wayland**: sessione RemoteDesktop *collegata* allo stream, con puntatore assoluto preciso (coordinate logiche, corretto con scaling frazionario) e tastiera via keysym (prima la tastiera usava XTest e arrivava solo alle app XWayland). Rotella invertita su Windows/X11 corretta. Nomi tasti speciali (`windows`, `ctrl_alt_del`) corretti.
- **Sicurezza**: rimossa la password universale `admin` accettata dal server.
- **Build Windows**: `screencast.rs` usava `zbus` (dipendenza solo Linux) senza `cfg`. Ora il modulo è solo Linux; `cargo check --target x86_64-pc-windows-msvc` passa.
- **AppImage**: il runtime AppImage impostava `LD_LIBRARY_PATH`/`GST_PLUGIN_SYSTEM_PATH_1_0` e GStreamer di sistema non trovava `pipewiresrc` (streaming Wayland rotto). Ora l'ambiente dei processi figli viene ripulito. Verificato: 32 fps.
- **Pacchetti**: `.deb`/`.rpm` ora dipendono da GStreamer + plugin PipeWire.
- Debug encoder: `NOVADESK_GST_DEBUG=1` mostra gli errori di GStreamer.

### ✅ Risolto (18/10/2026, pomeriggio): Streaming bloccato a ~30 fps, modalità server, release automatiche
- **FPS Wayland**: il limite era l'encoder GStreamer, non la rete. Misurato su 2160x1440 → 1620x1080 (profilo Bilanciato): la vecchia pipeline faceva ~40 fps perché (1) `jpegenc` riceveva chroma 4:4:4 (frame ~217 KB), (2) conversione colore prima dello scaling, (3) tutto su un solo thread. Ora: `videoscale` → `videoconvert` multithread (`n-threads=0`), formato forzato `I420` (4:2:0), code `leaky` tra sorgente/scaler e prima di `jpegenc` (pipeline su più thread). Risultato: ~120 fps di capacità di codifica e frame ~82 KB (2,6× meno banda).
- **Modalità server senza GUI**: `novadesk --server [--password <pw>] [--port <n>]` avvia solo il server HTTP/WebSocket e stampa ID, indirizzo e password. La password si può passare anche con la variabile `NOVADESK_PASSWORD` (non resta visibile in `ps`). Su Windows l'output va nella console da cui è stato lanciato. Il binario installato ora si chiama `novadesk` (`mainBinaryName`).
- **Password errata**: il client ora riceve davvero il messaggio "Password non valida" (prima la connessione veniva chiusa prima di inviarlo).
- **GitHub Actions** (`.github/workflows/release.yml`): a ogni push su `main` compila Linux (deb, rpm, AppImage su Ubuntu 22.04) e Windows (exe NSIS, msi) e li pubblica in una Release. Versione = `MAJOR.MINOR` di `tauri.conf.json` + numero di commit (vedi sezione *Release* in cima). I push di sola documentazione non avviano la build.
- **Repo**: storia riscritta in un unico commit iniziale (v1.0.0) per eliminare AnyDesk anche dai commit passati; aggiornati i `.gitignore`; tolti dal tracking (restano sul disco) `anydesk-8.1.0/` (binario proprietario, non redistribuibile), `__pycache__/` e `novadesk_config.json` (conteneva una password).

### ⚠️ Compatibilità nota
- **AppImage/deb/rpm**: x86_64. Le build locali richiedono glibc ≥ 2.39 (quella della macchina di sviluppo); quelle della GitHub Action sono compilate su Ubuntu 22.04 e girano anche su Ubuntu 22.04 / Debian 12 / Mint 21.
- **Modalità server**: serve comunque una sessione grafica attiva da condividere (GNOME Wayland, X11 o Windows) e il binario richiede le librerie di WebKitGTK installate, anche se la finestra non viene aperta. Su un server senza desktop non c'è nulla da catturare.
- **Streaming Wayland nativo**: solo GNOME (API Mutter) e serve GStreamer + `gstreamer1.0-pipewire` sul sistema (l'AppImage non li include). KDE/Sway Wayland usano il fallback xcap (lento).
- **Windows**: mai testato su macchina reale. Note: serve WebView2 (incluso in Win10/11), al primo avvio arriva il prompt del firewall per la porta 7860, SmartScreen avvisa perché l'exe non è firmato. Ctrl+Alt+Canc iniettato viene ignorato da Windows (SAS). Senza privilegi admin non si controllano le finestre elevate (UAC).

## 🎯 4. Il da farsi (Roadmap & Prossimi Passi)

### 📌 Fase Attuale:
1. **Avvio e Test Live**:
   - Avviare con `npm run tauri dev` in `client/` (oppure installare il pacchetto generato `client/src-tauri/target/release/bundle/deb/NovaDesk_0.1.0_amd64.deb`).
   - Collegarsi da browser smartphone digitando l'IP mostrato (es. `http://<IP_PC>:7860`).
2. **Packaging Windows (.exe)**:
   - Su macchina Windows, eseguire `cd client && npm run tauri build` per generare l'eseguibile installer `.exe` / NSIS.

### 📌 Fasi Successive:
1. **Piattaforma Android (App Nativa APK)**:
   - Inizializzare il target Android in Tauri v2 (`npm run tauri android init`).
   - Compilare l'APK installabile su smartphone e tablet con la stessa UI React.
2. **Rendezvous / Connessione via Internet (P2P / WebRTC)**:
   - Integrare protocollo di signaling per connettersi anche fuori dalla rete locale senza aprire porte sul router.
