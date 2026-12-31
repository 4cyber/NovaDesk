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
- **Cosa viene compilato**: il codice del commit appena pushato. Linux su `ubuntu-22.04` (`.deb`, `.rpm`, `.AppImage`), Windows su `windows-latest` (`.exe` NSIS per tutti gli utenti, con `novadesk-service.exe`), poi Android su `ubuntu-latest` (APK firmato, allegato alla stessa Release qualche minuto dopo). Ogni pacchetto desktop ha la sua firma `.sig` e la Release contiene `latest.json` per l'aggiornamento automatico. Durata indicativa: 25-35 minuti.
- **Versione**: `MAJOR.MINOR` da `client/src-tauri/tauri.conf.json` (campo `"version"`, ora `1.0.0`) + patch = primo numero libero tra i tag `vMAJOR.MINOR.*` (nessun tag → `.0`, poi `.1`, `.2`...). Per una nuova serie cambia `"version"` (es. `1.1.0` → prima release `v1.1.0`).
- **Push che NON creano release**: quelli che toccano solo `*.md`, `LICENSE*` o `.gitignore`.
- **Avvio manuale**: *Actions → Release → Run workflow* (ricompila l'ultimo commit di `main` come nuova patch).
- **Se la build fallisce**: nessuna release viene pubblicata per quel push; i log sono nella tab *Actions*.
- **NovaDesk Beta** (dal 16/11/2026): ogni push sul ramo `beta` avvia `.github/workflows/beta.yml`, che compila "NovaDesk Beta" senza pubblicare Release. Si scarica da *Actions → Beta → Artifacts*: `.deb` e `.AppImage` compilati su Ubuntu 24.04, installer Windows. Si installa accanto al NovaDesk normale, con nome, cartelle e porta (7870) suoi. Non si aggiorna da sola e su Windows non ha il servizio di sistema. Vedi `client/src-tauri/src/channel.rs`.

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
   - UI iniziale in stile *Cyber-Glassmorphism*, sostituita il 21/10/2026 da un design più sobrio (vedi sezione 3).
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
- **GitHub Actions** (`.github/workflows/release.yml`): a ogni push su `main` compila Linux (deb, rpm, AppImage su Ubuntu 22.04) e Windows (exe NSIS) e li pubblica in una Release. Versione = `MAJOR.MINOR` di `tauri.conf.json` + numero di commit (vedi sezione *Release* in cima). I push di sola documentazione non avviano la build.
- **Repo**: storia riscritta in un unico commit iniziale (v1.0.0) per eliminare AnyDesk anche dai commit passati; aggiornati i `.gitignore`; tolti dal tracking (restano sul disco) `anydesk-8.1.0/` (binario proprietario, non redistribuibile), `__pycache__/` e `novadesk_config.json` (conteneva una password).

### ✅ Risolto (21/10/2026): 60 fps su GNOME Wayland, mouse sfasato, build CI, nuova grafica
- **Causa dei ~33 fps** (verificata nel sorgente di Mutter 46 e misurando i PTS dei buffer): Mutter scarta ogni frame che arriva meno di `1/max-framerate` dopo il precedente, con l'intervallo troncato a µs interi (16 666 µs a 60,001 Hz). Gli intervalli reali di vblank oscillano tra 16 660 e 16 670 µs, quindi circa un frame su due veniva scartato (PTS consegnati quasi tutti a ~33 323 µs). Con buffer SHM era anche peggio: Mutter registra il frame in una callback idle con timestamp `g_get_monotonic_time()`.
- **Soluzione**: nuovo modulo `pwcapture.rs`, un consumatore PipeWire nativo (crate `pipewire`) che negozia `maxFramerate = 0/0`. Il controllo di range di SPA lo accetta (i prodotti incrociati valgono 0) e Mutter salta il limitatore (`max_framerate.num > 0` falso); `pipewiresrc` non può farlo perché le caps GStreamer non ammettono 0/0. Chiede buffer DMA-BUF lineari (Mutter fa solo un blit in GPU; noi li leggiamo via `mmap` + `DMA_BUF_IOCTL_SYNC`) con fallback a memoria condivisa (`NOVADESK_PW_SHM=1` lo forza). Se 0/0 venisse rifiutato entro 3 s si riparte con il framerate standard.
- **Encoder**: i frame grezzi vanno via stdin a `gst-launch-1.0 fdsrc ! rawvideoparse ! videoscale ! videoconvert ! jpegenc` (thread `run_encoder` in `screencast.rs`, sempre l'ultimo frame, riavvio su cambio qualità/risoluzione). Le dipendenze dei pacchetti passano da `gstreamer1.0-pipewire` a `gstreamer1.0-plugins-base`.
- **Misurato** (build debug, glxgears a 59 fps sullo schermo, client Node): 59-60 fps con tutti i profili (Alta ~226 KB/frame, Bilanciata ~100 KB, Veloce ~41 KB). Prima: ~33.
- **Mouse in alto a sinistra (client → host Linux GNOME con scaling)**: con scaling 125% lo stream è 1728x1152, xcap riporta 1382x921 (diviso di nuovo per lo scale) e il server usava quello come spazio coordinate. Mutter però mappa `NotifyPointerMotionAbsolute` come `x / scale`, quindi lo spazio giusto è la risoluzione fisica (2160x1440), ora letta da `org.gnome.Mutter.DisplayConfig`. Verificato catturando il cursore nei frame in 3 punti e su 5 sessioni consecutive.
- **Mouse su host Windows con scaling**: in `--server` il processo non era DPI-aware (lo diventa solo con la finestra Tauri), quindi enigo usava coordinate logiche e xcap fisiche. Ora `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` all'avvio del server (non testato su Windows reale, compila).
- **Build Linux in CI fallita**: `libspa 0.10` (via xcap) non compila con le header PipeWire 0.3.48 di Ubuntu 22.04. La Action ora scarica i pacchetti `libpipewire-0.3-dev`/`libspa-0.2-dev` di Ubuntu 24.04 (PipeWire 1.0), li estrae senza installarli e punta `PKG_CONFIG_PATH` alle loro header, solo per compilare. Il binario importa solo funzioni presenti da PipeWire 0.3.0, quindi i pacchetti girano ancora su 22.04. (Il primo tentativo con il PPA `pipewire-debian` è fallito: Launchpad ha risposto 503 per ore.)
- **Client**: nuova interfaccia (layout "Questo dispositivo" + "Connetti", tema chiaro/scuro di sistema, niente font remoti), viewer con schermata di connessione, barra a scomparsa, qualità a selettore, canvas dimensionato sul frame reale e mappatura del puntatore che tiene conto delle bande nere. Corretto un bug per cui ogni toast ricreava le callback e faceva ripartire l'effetto WebSocket del viewer.

### ✅ Fatto (21/10/2026, sera): impostazioni, tray, accesso non presidiato, prima release 1.0.0
- **Impostazioni** (`settings.rs`, JSON in `~/.config/novadesk/settings.json`, permessi 600): avvio con il sistema (`tauri-plugin-autostart`, voce lanciata con `--minimized`; su AppImage punta al file `.AppImage`), resta nella tray all'avvio automatico, chiusura nella tray (default attivo). Tray con menu *Apri / Esci*; `tauri-plugin-single-instance` riporta in primo piano l'istanza già aperta. Se la tray non è disponibile le opzioni relative si disattivano (altrimenti la finestra sparirebbe senza modo di riaprirla). La finestra parte nascosta (`visible: false`) e viene mostrata in `setup`.
- **Accesso non presidiato**: password fissa salvata come hash Argon2id, accettata insieme a quella temporanea anche da `--server`. Blocco per IP: 5 errori → 60 s; ogni errore risponde dopo 1 s. Verificato: fissa OK, temporanea OK, 5 errori → bloccato anche con la password giusta, altro IP non bloccato.
- **Sicurezza (bug grave preesistente)**: `GET /api/config` restituiva la password di sessione a chiunque in LAN e il client web la precompilava, quindi bastava aprire `http://IP:7860` per entrare. Ora la password esce solo verso 127.0.0.1; `/api/regenerate_password` e `/api/update_permissions` rispondono 403 se non chiamati in locale.
- **Release**: nuova numerazione (patch = primo numero libero tra i tag) e la vecchia `v1.0.0` (solo Windows, mouse sfasato) sostituita da questa.
- **Da verificare a mano**: avvio automatico e tray funzionano a runtime solo in un'app vera (compilati e collegati, ma non provati con un riavvio della sessione).

### ✅ Fatto (21/10/2026, notte): icona tray, revisione di sicurezza, aggiornamento automatico
- **Icone** (nuova grafica dalla 1.0.8, sorgente `client/icona.png` 2048 px): `client/app-icon.png` (immagine intera, angoli arrotondati, da 64 px in su) e `client/app-icon-small.png` (inquadratura stretta su alba e orizzonte) per tray (`icons/tray.png`, incorporata nel binario), `32x32.png`, `Square30x30`/`Square44x44` e le taglie 16-48 di `icon.ico`. Per rigenerare: `npx tauri icon app-icon.png`, poi rimettere le taglie piccole dalla variante small, cancellare `icons/ios/` e rimettere il primo piano Android (sotto).
- **Sicurezza** (`server.rs`):
  - le richieste "locali" (password in `/api/config`, rigenerazione, permessi) richiedono peer loopback, Host loopback (contro il DNS rebinding) e nessun Origin estraneo (contro il CSRF);
  - i tentativi di login vengono contati prima della verifica, così anche 30 connessioni in parallelo ottengono solo 5 tentativi;
  - le connessioni non autenticate vengono chiuse dopo 10 s e i messaggi del client sono limitati a 64 KB.
  Verificato con test unitari e dal vivo. `cargo audit` non riporta vulnerabilità (solo dipendenze non mantenute dello stack GTK/zbus); `npm audit`: 0.
- **Protocollo in chiaro**: risolto il 21/10 sera, vedi la sezione sulla cifratura qui sotto.
- **Aggiornamento automatico**: `tauri-plugin-updater`, endpoint `https://github.com/4cyber/NovaDesk/releases/latest/download/latest.json`, verifica la firma con la chiave pubblica in `tauri.conf.json`. Si offre ma non si installa mai da solo.
  - **Non attivo finché il repo è privato**: GitHub risponde 404 a `latest.json` e ai pacchetti per chi non è autenticato. Il repo resterà privato finché l'app non è stata testata a fondo e giudicata sicura (in particolare: host Windows non provato). Fino ad allora gli aggiornamenti si installano a mano dalla pagina della release.
  - **Chiave privata**: `~/.tauri/novadesk-updater.key` (password in `~/.tauri/novadesk-updater.password`), copiata nei secret GitHub. **Va conservata in un backup**: se si perde, le app installate non accetteranno più aggiornamenti.
- **CI**: `apt-get` con più tentativi e senza traduzioni; header PipeWire 1.0 dall'archivio Ubuntu invece che dal PPA (vedi sopra).

### ✅ Fatto (21/10/2026, notte): connessione cifrata e autenticata (protocollo 1)
- **Scelta**: niente TLS (certificati autofirmati rifiutati dai webview, avvisi nel browser del telefono). Si usa un PAKE: **CPace su ristretto255** + **ChaCha20-Poly1305**. Specifica del formato in testa a `src-tauri/src/secure.rs`; lato client `client/src/secure/channel.ts` (librerie `@noble`, JavaScript puro perché su `http://IP` non esiste `crypto.subtle`).
- **Password**: quella temporanea entra come SHA-512; quella fissa come l'output Argon2id già salvato (il client lo ricalcola con sale e parametri ricevuti nel `hello`), quindi non va reimpostata. Il client non sa quale password è stata digitata: esegue due scambi in parallelo e l'host tiene quello il cui tag di conferma è valido.
- **Garanzie**: password mai trasmessa; nessun attacco offline per chi intercetta; un tentativo per connessione per chi attacca attivamente (limitato dal blocco per IP); autenticazione reciproca (il client verifica il tag dell'host); chiavi nuove a ogni sessione; replay e manomissioni chiudono la sessione.
- **Client web**: dal 26/10 è generato dallo stesso codice React dell'app (`client/src/WebApp.tsx` + `RemoteViewer`), con `npm run build:web` (incluso in `npm run build`). Il risultato è `static/novadesk-web.js` + `.css`, che sta nel repo perché il server lo incorpora con `include_str!`. L'host serve `/`, `/novadesk-web.js`, `/novadesk-web.css` e `/logo.png`.
- **Incompatibile con la v1.0.0**: i client vecchi ricevono "Versione di NovaDesk non compatibile".
- **Verificato**: vettori di test identici tra Rust e JS; test unitari (chiavi uguali, password o tipo sbagliati, punti non validi, replay); end-to-end con il server reale: password temporanea, password fissa, password errata, 0 JPEG in chiaro intercettati, bundle servito dall'host, client web in un browser vero senza contesto sicuro.
- **Costo**: handshake ~0,4 s (Argon2 nel client se è impostata la password fissa); decifratura in JS ~1,6 ms per frame da 150 KB.

### ✅ Fatto (21/10/2026, notte): rilevamento automatico dei PC in rete
- `discovery.rs`: ogni host (anche `--server`) si annuncia via mDNS/DNS-SD come `_novadesk._tcp.local.` (istanza `NovaDesk <ID>`, TXT `id`, `name` = nome del computer, `os`, `proto`) e cerca gli altri; crate `mdns-sd` (puro Rust, convive con Avahi e con l'mDNS di Windows).
- Dashboard: sezione "Nella tua rete" aggiornata ogni 3 s (comando `list_lan_devices`); "Connetti" usa la password scritta nel campo o la chiede. Impostazione "Visibile nella rete" (`lan_visible`, default attivo) che ritira subito l'annuncio.
- Verificato: due daemon sulla stessa macchina si trovano e si perdono con `set_visible(false)`; Avahi di sistema risolve l'annuncio del server headless con indirizzo, porta e TXT.
- Limiti: solo IPv4 nella lista; il client web dal browser non può usare mDNS; l'ID NovaDesk è salvato nelle impostazioni dal 26/10 (prima cambiava a ogni avvio e un PC riavviato compariva due volte).

### ✅ Fatto (21/10/2026, notte): app Android (solo viewer)
- Il crate è diviso: `src/desktop.rs` (host + viewer) e `src/mobile.rs` (solo viewer); i moduli host e le loro dipendenze (server, cattura, input, tray, autostart, updater, mDNS, crittografia lato host) sono compilati solo su desktop (`cfg(desktop)` e dipendenze sotto `cfg(not(any(target_os = "android", target_os = "ios")))`). Il viewer e la cifratura lato client sono in JS, quindi identici su Android.
- Progetto Android in `src-tauri/gen/android` (generato da `tauri android init`, nel repo): compile/target SDK 36, min SDK 24, `usesCleartextTraffic=true` anche in release (serve `ws://` verso la LAN; la riservatezza la dà la nostra cifratura), firma release da `gen/android/keystore.properties` o variabili `NOVADESK_ANDROID_KEYSTORE*`. Icona adattiva: primo piano = immagine intera senza angoli (`ic_launcher_foreground.png`, Android ne mostra il centro), sfondo `#04002B`; `ic_launcher`/`ic_launcher_round` da `tauri icon`.
- Interfaccia: su Android niente colonna "Questo dispositivo", impostazioni, rete e aggiornamenti; nel viewer c'è il pulsante tastiera (testo → `text_input`, cancella/invio → tasti) e la barra va a capo sugli schermi stretti.
- CI: job `android` dopo le build desktop, APK universale (arm64, armv7, x86_64) allegato alla Release come `NovaDesk_<versione>_android.apk`.
- **Toolchain locale** (installata il 21/10 nella home, senza sudo): JDK 17 in `~/.local/jdk-17`, SDK in `~/Android/Sdk`, ambiente con `source ~/Android/env.sh`. Chiave di firma APK in `~/.android-keys/` (**da conservare in backup**: senza, gli aggiornamenti dell'APK non si installano sopra quello vecchio).
- **Verificato**: APK release firmato (11 MB) costruito in locale; interfaccia mobile e viewer in formato telefono provati nel browser con emulazione touch contro un host reale. **Non provato su un telefono vero.** L'emulatore Android su questo PC va in OOM (7,6 GB di RAM) e il sistema lo chiude.
- **Da fare**: rilevamento mDNS anche su Android (serve un `MulticastLock` lato Kotlin), controllare il telefono da PC (MediaProjection + servizio di accessibilità, progetto a parte).

### ✅ Risolto (23/10/2026): FPS bassi con host Windows
- **Causa** (misurata su i5-8400, 1920x1080, profilo Bilanciato): la vecchia pipeline faceva ~5 fps. Per ogni frame: cattura GDI `BitBlt` di xcap (~40 ms), `image::imageops::resize` Triangle su un solo thread (~150 ms), JPEG su un solo thread (~20 ms), tutto in sequenza. In più il timer di Windows a 15,6 ms allungava le pause di pacing a 15,6/31 ms (tetto ~38 fps) e `flow.sent()` veniva contato dopo l'invio, per cui un ack rapido arrivava prima e gonfiava il contatore dei frame in volo.
- **Soluzione**: nuovo modulo `dxgi.rs` con DXGI Desktop Duplication (frame già composti da DWM sulla GPU, solo quando lo schermo cambia, adattatore giusto anche sui portatili con due GPU, texture di staging riusata); se non disponibile (schermo ruotato, HDR, secondo viewer contemporaneo, `ACCESS_LOST` per UAC/cambio risoluzione) si usa GDI e si riprova dopo 1 s. Resize con `fast_image_resize` (SIMD + rayon, ~7 ms). Codifica JPEG di più frame in parallelo (fino a 3, `FuturesOrdered`, inviati in ordine; i frame in codifica contano nel budget di `FlowControl`). Cursore disegnato dopo lo scaling (più nitido). `timeBeginPeriod(1)` durante lo streaming. `flow.sent()` prima dell'invio (anche nel ramo Wayland).
- **Misurato** (stessa macchina, `run_streamer` reale con viewer simulato che conferma subito ogni frame, schermo che cambia sempre): Alta ~50 fps (~270 KB/frame), Bilanciata ~55 fps (~100 KB), Veloce ~57 fps (~34 KB). Prima: ~5. Il limite residuo è il pacing a 16 ms + la codifica JPEG. Non ancora provato con un viewer vero in rete.

### ⚠️ Compatibilità nota
- **AppImage/deb/rpm**: x86_64. Le build locali richiedono glibc ≥ 2.39 (quella della macchina di sviluppo); quelle della GitHub Action sono compilate su Ubuntu 22.04 e girano anche su Ubuntu 22.04 / Debian 12 / Mint 21.
- **Modalità server**: serve comunque una sessione grafica attiva da condividere (GNOME Wayland, X11 o Windows) e il binario richiede le librerie di WebKitGTK installate, anche se la finestra non viene aperta. Su un server senza desktop non c'è nulla da catturare.
- **Streaming Wayland nativo**: solo GNOME (API Mutter) e serve GStreamer (`gstreamer1.0-tools`, `-plugins-base`, `-plugins-good`) sul sistema (l'AppImage non lo include). KDE/Sway Wayland usano il fallback xcap (lento).
- **Windows**: mai testato su macchina reale. Note: serve WebView2 (incluso in Win10/11), al primo avvio arriva il prompt del firewall per la porta 7860, SmartScreen avvisa perché l'exe non è firmato. Ctrl+Alt+Canc iniettato viene ignorato da Windows (SAS). Senza privilegi admin non si controllano le finestre elevate (UAC).

## 🎯 4. Il da farsi (Roadmap & Prossimi Passi)

> Aggiornato il 22/10/2026. Ultima release: v1.0.3 (desktop + Android).

### 🐞 Segnalazioni dai primi test (22/10/2026)
1. **Tasto destro**: corretto il 26/10, da riprovare. Il menu del webview locale (Ricarica, Ispeziona...) ora è disattivato in tutta l'app, tranne nei campi di testo. Verificato su Linux→Linux: il clic destro arriva all'host e apre il menu remoto. Da provare con host Windows.
2. **Copia e incolla**: risolto il 26/10 con gli appunti condivisi (solo testo, in tutte e due le direzioni, `clipboard.rs`). Le scorciatoie arrivavano già, mancava la sincronizzazione degli appunti. Verificato con l'host Linux; da provare su Windows e nell'app vera.
3. **Connessioni recenti**: risolto il 26/10. La password fissa viene ricordata in forma derivata (l'output Argon2 per il sale dell'host, mai la password) e i recenti si collegano senza riscriverla (icona lucchetto). Se sull'host la password fissa cambia, la credenziale viene scartata. Senza password salvata, "Connetti" chiede di inserirla invece di fallire.
4. **Host Windows: qualità e FPS bassi**: risolto il 23/10 (DXGI + codifica parallela, ~55 fps). Da riprovare con un viewer vero.
5. **App Android, tastiera**: corretto il 26/10, da provare su un telefono vero. C'è un pulsante tastiera fisso in basso a destra (prima era nella barra che si nasconde). La tastiera resta aperta toccando lo schermo remoto. Il testo si ricava dal confronto del campo nascosto (`softKeyboard.ts`), quindi parole composte e correzione automatica di Gboard non duplicano più le lettere. Verificato in Brave headless con touch e IME emulati. L'apertura automatica quando si tocca un campo di testo remoto non c'è: richiederebbe di sapere dall'host dove si trova il cursore di testo.
6. **Mouse lento su Windows**: probabilmente era un effetto dei ~5 fps (il cursore è disegnato nei fotogrammi). Da riprovare con DXGI.

### 🐞 Segnalazioni del 27/10/2026
1. **Windows → Windows: stream fermo a 0 fps** dopo un po' di sessione, senza riprendersi (si è dovuto usare AnyDesk). Era comparsa una richiesta admin poco prima, non subito prima del blocco; sugli altri PC andava. Causa più probabile: Windows è passato a un **desktop protetto** (richiesta UAC o schermata di blocco), che un processo normale non vede né controlla: immagine ferma e input che non arriva finché qualcuno non risponde davanti al PC. Un *panic* è escluso: in release c'è `panic = "abort"`, l'host si sarebbe chiuso.
   Fatto il 27/10 (da provare su Windows):
   - l'host riconosce il desktop protetto (`securedesk.rs`, `OpenInputDesktop`) e il viewer mostra un avviso in alto; nel frattempo la cattura è sospesa e riparte da sola, con un fotogramma nuovo, quando torna il desktop normale;
   - a schermo fermo l'host rimanda l'immagine ogni 3 s e su Windows ricrea Desktop Duplication: se la cattura si incastra, si riprende da sola;
   - battito `host_status` ogni 2 s: il viewer chiude con un avviso dopo 10 s di silenzio (prima restava appeso per sempre); il viewer manda `ping` ogni 2 s e l'host chiude la sessione dopo 60 s di silenzio. Entrambi solo se l'altro lato è aggiornato, quindi compatibile con le versioni precedenti;
   - il contatore FPS scende davvero a 0 quando non arrivano fotogrammi (prima restava fermo sull'ultimo valore).
   Verificato su Linux (host in Xephyr, client web in Brave headless): un fotogramma ogni ~3,6 s a schermo fermo, viewer chiuso dopo ~10 s con l'host congelato, host che chiude dopo 60 s con il viewer congelato. Il modulo Windows compila (controllato a parte, il crate completo non si compila per Windows da Linux); il riconoscimento del desktop protetto va provato su un PC Windows vero.
2. **Finestra UAC (richiesta admin) invisibile**: il riquadro compare sul "desktop sicuro" di Windows, che un processo utente non può catturare né controllare. Ora il viewer almeno lo dice (vedi punto 1). La soluzione vera è il **servizio di sistema**, in "Miglioramenti importanti".
3. ~~**Copia-incolla di file dal remoto (Windows ↔ Windows, app 1.0.5)**~~ (28/10: con l'ultima versione i PDF arrivano giusti; vedi anche il punto 4): da questo PC al remoto funziona, dal remoto a questo PC no (prova con un PDF). Passa dalla stessa ricezione dei file del punto 4, probabile causa comune.
4. ~~**PDF ricevuto corrotto (dal remoto a questo PC, Windows ↔ Windows)**~~ (risolto con l'ultima versione, segnalato il 28/10; dal 28/10 ogni file ricevuto è controllato anche con SHA-256): il file arriva ma non si apre. Il codice non mostra errori evidenti (ordine dei pezzi e lettura del corpo in WebView2 controllati). Dal 27/10 la ricezione controlla la dimensione e scarta i file incompleti con un errore preciso: alla prossima prova si capisce se mancano o avanzano byte. Da verificare anche che il PDF originale si apra sul PC remoto.

### 🐞 Segnalazioni del 28/10/2026
1. **Avvio automatico e avvio nella tray su Windows**: funzionano.
2. **Blocco di mouse e tastiera su Windows**: non funziona affatto. Il codice (`inputblock.rs`) sembra corretto; da capire il sintomo: il pulsante si attiva? compare la scritta in alto sul PC remoto? arriva un errore? Va verificato anche che l'host avesse davvero la versione con il blocco: l'aggiornamento automatico non funziona finché il repo è privato, e un host 1.0.5 ignora la richiesta in silenzio.
3. **Massimo ~40 fps in modalità Bilanciata (Windows ↔ Windows)**: causa trovata e corretta il 28/10, vedi `pre-commit.md`.

### ✅ Versione 1.0.14 (25/11/2026, su `beta`, candidata alla prima release pubblica)
Dettagli nei messaggi di commit del 25/11.
- **Sicurezza (revisione della 1.0.13)**:
  - L'host firma ogni sessione con la sua chiave persistente (= ID Internet): la rubrica sposta o unisce le schede solo dopo questa prova, non per un annuncio mDNS.
  - L'ID breve si riprende un record pkarr dirottato, anche se datato nel futuro (provato su dns.iroh.link). Il viewer usa la chiave salvata.
  - Spegnere Internet non blocca più gli accessi LAN.
  - Servizio Windows: il segno lo scrive solo un disinstallatore lanciato dall'installer, con l'ora reale.
- **Velocità**:
  - Mouse dal viewer riapplicato col ritmo con cui è stato fatto (`playout.rs`), `TCP_NODELAY`.
  - GNOME Wayland nel ciclo comune (zone cambiate; GStreamer non serve più).
  - X11 con MIT-SHM e XTest assoluto.
  - DXGI che aspetta il fotogramma successivo; primo fotogramma al profilo del viewer.
  - Decifratura del viewer in un worker.
- **Provare il Wayland senza sessione Wayland**: `gnome-shell --headless --wayland --virtual-monitor 1920x1080` dentro `dbus-run-session`.
- **Da provare dal vivo**: host Windows (DXGI, mouse, servizio negli aggiornamenti), Android (worker, tocco), relay vero, GNOME Wayland vero con scaling e due monitor, rubrica dopo un cambio di IP con due PC alla 1.0.14.

### ✅ Versione 1.0.13 (21/11/2026)
Dettagli nei messaggi di commit (16/11 e 21/11).
- **Video H.264 via Internet** con OpenH264 di Cisco scaricato a runtime, riserva JPEG, controllo di flusso che ignora il ritardo fisso della linea. Provato il 21/11 su un host Windows vero (OneXPlayer 1S) via hotspot e relay: 54 fps a 175 KB/s con 12 fotogrammi in viaggio (prima 6: 34 fps).
- **ID breve**: l'ID NovaDesk a 9 cifre punta all'ID Internet tramite un record firmato sul relay pkarr gratuito di n0 (chiave ricavata dalle cifre con Argon2id). Chi conosce le cifre può sovrascrivere il puntatore, ma il PAKE ferma un host falso.
- **Rubrica per ID**: i PC salvati seguono il loro ID NovaDesk quando cambia l'IP.
- **Android**: "Nella tua rete" con mDNS e `MulticastLock`.
- **Installer Windows**: il servizio sopravvive all'aggiornamento a mano ("disinstalla prima").
- **Da provare dal vivo** (lunedì 23/11): viewer vero Windows e Android sul video H.264 (a schermo fermo un carattere digitato deve comparire subito), collegamento con le 9 cifre da un'altra rete, rubrica dopo un cambio di IP, servizio dopo un aggiornamento a mano, "Nella tua rete" sul telefono.

### ✅ Versione 1.0.16 (31/12/2026, su `beta`)
Dettagli nei messaggi di commit del 31/12.
- **Android**: `androidApp.ts` e `MainActivity.ViewerBridge` (schermo acceso, barre nascoste, sfondo nero, lucchetto multicast rilasciato durante la sessione), tasto Indietro, scala di "Auto" adattata al display (`fitScale`, da 0,6 a 1, solo in rete locale: via Internet scala già l'host), tocco tenuto + trascinamento, trackpad a pixel interi con resto, barra compatta che si nasconde. "Scarica" tolto nell'app Android: la WebView scarta i download della pagina.
- **Immagine da ridisegnare**: il viewer rimanda `set_quality` (ogni host risponde con un'immagine intera) a canvas ripristinato, JPEG non decodificato o telefono di nuovo in primo piano.
- **Monitor cambiati durante la sessione**: `watch_monitors` ogni secondo, due letture uguali prima di ripartire; messaggio `monitor` con il nuovo elenco (i viewer vecchi leggono solo l'indice).
- **CI Windows**: i passi giravano in PowerShell, che guarda solo l'ultimo comando: il clippy del servizio falliva senza che si vedesse. Ora bash.
- **Verificato**: clippy Linux e Windows (app e servizio), test Rust e di protocollo, interfaccia in Chromium con tocco emulato, cambio di risoluzione con un host in Xephyr (puntatore esatto, con la 1.0.15 finiva altrove), compatibilità con la 1.0.15 pubblicata nei due versi (test di protocollo).
- **Da provare dal vivo**: tutto Android su telefono vero (ponte nativo, tasto Indietro, rotazione, fluidità), host Windows e GNOME Wayland con risoluzione o monitor cambiati.

### ✅ Fatto il 9/12/2026 (su `beta`)
- **Autore dell'app**: `bundle.publisher`/`copyright` = "Andrea Belli - 4cyber" (prima Windows mostrava "novadesk", ricavato dall'identifier); `authors` nei due `Cargo.toml`. Da verificare dopo la build: Editore in "App installate", proprietà dell'exe, Maintainer del .deb.
- **Home**: nelle schede dei dispositivi la riga principale è l'ID NovaDesk, sotto nome e indirizzo (i salvati senza ID restano col nome).
- **Android, crash del lettore QR** (1.0.14): R8 toglieva i costruttori vuoti dei `ComponentRegistrar` di ML Kit, creati via reflection; `BarcodeScanning.getClient()` riceveva null. Regole `-keep` in `gen/android/app/proguard-rules.pro`. Provato su Pixel 10 Pro XL (Android 17) con APK release locale: scansione e collegamento ok.
- **Dependabot**: `cookie` 0.18.2 → 0.18.3 (GHSA-8wcq-xq25-7fhm; la feature dei cookie privati non era comunque attiva). `glib` 0.18 (GHSA-wrw7-89jp-8q8g) non aggiornabile finché Tauri usa GTK3: `VariantStrIter` non è usato da nessuna dipendenza né dal nostro codice.

### ✅ Versione 1.0.12 (11/11/2026, su `beta`)
Dalle prove dell'11/11 con la 1.0.11 (per il resto tutto bene, Internet molto più veloce e utilizzabile).
- **Qualità via Internet troppo bassa anche in "Alta"**: l'host abbassava qualità *e* scala di tutta l'immagine a gradini (`LINK_STEPS`, fino a ×0,45 e ×0,42) qualunque profilo fosse scelto. Ora il viewer chiede `set_quality { stretch: true }` e l'host tiene l'immagine al profilo scelto: solo i cambiamenti oltre il 10% dello schermo (`LIGHT_SHARE`) vanno più leggeri, come zone più piccole che il viewer allarga sopra la sua immagine (`RawFrame::encode_light`, `pack_stretched`, messaggio cifrato `KIND_STRETCH = 4`); i cambiamenti piccoli restano nitidi. Quando per 400 ms (`REFINE_AFTER`) non si muove più nulla di grande, la zona rimasta leggera viene rimandata nitida dal fotogramma che il viewer ha già (`encode_area`). I profili scelti a mano scendono al massimo di 2 gradini (`MANUAL_STEPS`).
- **Profilo "Auto", predefinito**: scala 1,0 e qualità 85 con `adaptive: true`, cioè tutti i gradini disponibili. Con host che non annunciano la funzione `adaptive` resta il vecchio passaggio a "Veloce" sui relay.
- **Misura del collegamento**: le immagini intere mandate apposta (prima, cambio profilo, rifinitura) non contano più nei tempi di conferma (`FlowControl::sent(measured)`), altrimenti un collegamento lento sembrava peggiore di com'è. A schermo fermo il rinfresco ogni 3 s non rimanda più nulla ai viewer che disegnano le zone (`FrameSource::refresh` conserva `previous`): resta il ripristino della cattura.
- **LAN che fallisce → Internet**: prima si passava all'ID Internet solo se il controllo di 2 s nella schermata iniziale falliva; se il PC risultava "rilevato" o il controllo passava e poi la connessione no, finiva con un errore. Ora anche il viewer, se il socket non si apre (o non si apre entro 5 s, `LAN_CONNECT_MS`), chiede all'app un'altra strada (`onUnreachable` → ID Internet del PC salvato). Vale solo per i PC che hanno annunciato il loro ID in una connessione LAN precedente, e solo sull'app desktop.
- **Android, schermata bianca dopo l'accesso con password**: **non riprodotta** (app in Brave headless con telefono emulato, password temporanea e fissa, CPU rallentata 6×: nessun errore). Aggiunti `ErrorBoundary` (messaggio d'errore al posto della pagina vuota) e la chiusura della tastiera prima di aprire il viewer. Se si ripresenta: collegare il telefono via USB e leggere `adb logcat`.
- **Verificato**: test `large_changes_go_light_and_get_sharp_again`, `only_auto_goes_all_the_way_down`, `frames_sent_on_purpose_do_not_measure_the_link`; clippy Linux e Windows; `npm run test:host`; dal vivo con host X11 in Xephyr dietro un proxy a 120 KB/s: durante un video solo zone leggere, a video fermo una zona nitida e poi nessun traffico; ripiego su Internet con un indirizzo che risponde al controllo e poi non più.
- **Non coperto**: host Linux con GNOME su Wayland (JPEG interi da `gst-launch`: lì resta il comportamento della 1.0.10). **Da provare dal vivo**: host Windows via relay in Auto e in Alta; LAN → Internet tra due reti vere; Android su telefono vero.

### ✅ Versione 1.0.11 (10/11/2026)
- **Solo le zone che cambiano**: l'host confronta ogni fotogramma con il precedente a quadrati di 64 px (`changed_areas`), li unisce in rettangoli (max 12) e li manda come JPEG ritagliati dall'immagine già scalata (`RawFrame::encode`, `Encoded::Patches`, messaggio cifrato `KIND_PATCH = 3`, formato in `pack_patches`). Fotogramma intero al primo fotogramma, al cambio di qualità/scala, al rinfresco a schermo fermo (3 s), dopo un errore di codifica e oltre il 60% dell'immagine.
- **Compatibilità**: il viewer lo chiede con `set_quality { patches: true }`; host e viewer vecchi continuano a fotogrammi interi. Il viewer disegna tutto nell'ordine di arrivo.
- **Non coperto**: host Linux con GNOME su Wayland (JPEG prodotti da `gst-launch`, `screencast.rs`).
- **Verificato**: test `patches_rebuild_the_whole_frame` e `changed_areas_follow_what_changed`, clippy Linux e Windows, `npm run test:host`. **Non provato dal vivo**: da provare con host Windows (scrivere, trascinare finestre, video, cambio qualità e monitor; nessun pezzo di immagine vecchia deve restare).

### ✅ Versione 1.0.10 (10/11/2026)
- **Tasti che restavano premuti sull'host** (numeri che non scrivevano, lettere che aprivano scorciatoie di Windows): se il viewer perdeva il fuoco con un modificatore premuto il rilascio non arrivava mai. Il viewer tiene l'elenco dei tasti premuti e li rilascia a fuoco perso, in secondo piano e a fine sessione (`key_up` + `release_keys`); l'host ricorda i tasti tenuti e li rilascia con `release_keys` e alla fine di ogni sessione autenticata, azzerando su Windows `held_mods` e `shortcut_keys` (`input.rs`).
- **Internet lento che cadeva**: `ACK_TIMEOUT` di 500 ms faceva accumulare fotogrammi nella connessione sui collegamenti lenti. `FlowControl`/`LinkState` (`server.rs`) misurano il tempo invio→ack: finestra di 3/2/1 fotogrammi e immagine più leggera a gradini (`LINK_STEPS`), che risale dopo 8 s buoni; `ACK_TIMEOUT` a 4 s; il viewer via Internet tollera 30 s di silenzio.
- **LAN prima di Internet**: un PC salvato con ID Internet si prova prima al suo indirizzo (`lanReachable`, 2 s); avviso quando l'ID viene salvato.
- **Android**: la deviazione su Internet è solo desktop (prima i PC salvati non partivano); decoder con ripiego sul thread principale.
- **Relay personale**: iroh chiama sempre `/relay` e `/ping` alla radice, quindi gli indirizzi con percorso vengono rifiutati; testo esplicativo e avviso se non risponde.
- **Da provare** (nulla di questo è stato provato dal vivo): Alt+Tab e tasto Win sul viewer verso host Windows; Internet tra due reti diverse con entrambi aggiornati (fluidità, disconnessioni, diretta/relay); PC salvato da telefono Android; relay personale alla radice di un host.
- **Idea per dopo**: codec video (H.264) al posto dei JPEG, l'unico modo per ridurre davvero la banda via relay.

### ✅ Versione 1.0.9 (29/10/2026, ramo di test rinominato `beta`)
- **Tastiera su host Windows**: con Maiusc/Bloc Maiusc non scriveva nulla (enigo teneva il byte di Maiusc di `VkKeyScanExW` nel tasto virtuale, 0x141 non valido). Ora i tasti che producono un carattere, senza Ctrl/Alt/Win, vanno come testo Unicode; con Ctrl/Alt/Win come tasto virtuale del layout dell'host. AltGr preme Alt destro.
- **Mouse con scaling 120-150% su Windows**: l'agente del servizio di sistema ora è DPI-aware (prima enigo e GetCursorPos lavoravano in unità logiche).
- **Un solo puntatore**: `set_quality` con `cursor: false` e l'host non disegna il suo puntatore; ricompare quando lo muove chi è al PC remoto (`moved_on_host`). Automatico con mouse/trackpad, pulsante nella barra. Non su GNOME Wayland (cursore incorporato da PipeWire).
- **Internet**: misurato che i relay gratuiti di n0 portano ~1 MB/s con latenza fino a 500 ms (5-7 fps). Il viewer mostra "diretta"/"relay" e la latenza (`internet_link`) e su relay passa da solo a "Veloce".
- **Da provare**: Maiusc, Bloc Maiusc, AltGr e scorciatoie su host Windows; mouse a 125% con il servizio attivo; puntatore unico; indicatore diretta/relay tra due reti diverse.

### ✅ Versione 1.0.8 (28-29/10/2026, Release dal ramo `aggiornamento-29-10`)
- **Accesso via Internet con iroh** (facoltativo, spento di default): P2P diretto, relay n0 gratuiti o personale, nessun server del progetto; ID Internet lungo (chiave pubblica) con copia, link `novadesk:<ID>` e QR. Il viewer passa da un proxy WebSocket locale verso iroh. I PC salvati ricordano l'ID: "Connetti" usa la LAN se il PC c'è, altrimenti Internet. Android e client web: non disponibile.
- **Richieste di accesso senza password**: scambio `request` nel PAKE, codice di verifica di 4 cifre uguale sui due schermi, riquadro Accetta/Rifiuta con 30 s; opzione "Chiedi conferma per ogni connessione".
- **Solo trasferimento file**: pulsante "File" accanto a "Connetti"; l'host non cattura e ignora l'input; segnato nel registro accessi.
- **Sicurezza**: `/ws` solo da origini fidate, CSP nell'app e intestazioni sul client web, cartella appunti privata su Linux, appunti del viewer solo con file ricevuti, API HTTP della password solo in debug, limiti ai parametri Argon2.
- **Android**: contenuto fuori dalle barre di sistema e dalla tastiera, linguetta della barra del viewer toccabile.
- **Altro**: Novità nelle impostazioni (`changelog.ts`) con banner dopo un aggiornamento; errore chiaro per file spariti dal PC remoto; nuova icona; CI di soli test (`test.yml`) sui rami diversi da `main`.
- **Misurato** su PC Windows reale in LAN: 45-54 fps in tutti i profili; file (30 MB, nomi accentati, cartelle vuote) inviati e ricevuti correttamente.
- **Da provare**: Internet tra due reti davvero diverse (anche Windows) e relay personale; richieste di accesso con l'app nella tray su Windows, dal telefono e dal client web; CSP su WebView2 e Android; incolla file; Android (barre, tastiera, linguetta, pulsante File); banner Novità dopo un aggiornamento vero; icona nuova su Windows, Linux e Android.
- **Limiti noti**: client web su `http://`; il limite globale di 30 errori/min si può esaurire da Internet; `settings.json` rubato vale come la password fissa.

### 🔴 Prima di rendere pubblico il repo (bloccanti)
Il repo resta privato finché l'app non è testata a fondo e giudicata sicura. Fino ad allora l'aggiornamento automatico non funziona (vedi sezione 3).
1. **Test reale su Windows** (mai fatto):
   - Windows come host: mouse con scaling 125-150%, FPS, firewall (porta 7860 e mDNS), `novadesk --server` da terminale;
   - Windows come client verso Linux;
   - ~~tray, chiusura nella tray, avvio automatico dopo un riavvio~~ (funzionano, segnalato il 28/10); password non presidiata.
2. **Test dell'APK su un telefono vero**: connessione, trackpad/tocco diretto, tastiera, rotazione.
3. **Avvio automatico e tray su Linux** dopo un riavvio vero della sessione (GNOME con AppIndicator).
4. **Aggiornamento automatico**: verificarlo end-to-end (si può fare prima con un repo pubblico di prova).
5. ~~**Controllo della storia git**~~: fatto il 26/10. `main` non contiene chiavi, token, password, keystore né file di terzi (AnyDesk era solo nei primi commit, rimasti in un ramo locale ora cancellato). Nei commit c'è l'email personale dell'autore: lasciata per scelta (vedi il punto 6).
6. **Email personale nei commit** (deciso l'11/11 di toglierla, da fare più avanti): dal commit della licenza (`b72a5e9`) i nuovi commit usano l'indirizzo anonimo di GitHub `17654599+4cyber@users.noreply.github.com` (impostato in `git config` di questo repo, non globale). Restano da fare:
   - riscrivere i commit vecchi con l'indirizzo anonimo (`git filter-repo --email-callback` o `--mailmap`): cambiano tutti gli hash e serve un push forzato su `main` e `beta`, quindi una volta sola e subito prima di rendere pubblico il repo; i cloni esistenti vanno rifatti;
   - su GitHub, *Settings → Emails*: attivare "Keep my email addresses private" e "Block command line pushes that expose my email".
7. **Licenza**: ~~scelta~~ GPL-3.0-or-later l'11/11 (`LICENSE`, campi nei `Cargo.toml` e `package.json`, sezione nel README).
8. **Velocità da Android in LAN** (11/11): con l'APK 1.0.11 verso un host 1.0.12 l'accesso con password funziona, ma l'immagine era molto lenta. Probabile causa la prova stessa (host compilato in debug, cattura dentro Xephyr con un video a 30 fps): da rimisurare con la Release, telefono verso un PC Windows.
9. **Strada alternativa per l'aggiornamento automatico** (se servisse prima di rendere pubblico il codice): un secondo repo pubblico con le sole Release, dove la CI pubblica e da cui l'app si aggiorna.

### ✅ Fatto il 28/10/2026 (da provare su Windows)
- **Controlli di sicurezza prima del servizio, tutti fatti**: limite tentativi anche globale (30/min) e per prefisso IPv6 /64; massimo 32 handshake insieme, messaggi pre-autenticazione oltre 4 KB rifiutati, elenco schermi letto solo dopo l'autenticazione; fuzzing dell'handshake (1000 connessioni) senza problemi; `cargo audit` da 4 vulnerabilità a 0 (`zip` 9.1.3, `crossbeam-epoch` 0.9.21); prototipo Python rimosso (accettava `admin` come password); registro accessi.
- **Servizio di sistema Windows a ruoli separati** (`service/`, `novadesk-service.exe`): SYSTEM senza rete, agente nella sessione dell'utente su named pipe protetta, input e cattura sul desktop attivo (UAC, schermata di blocco, finestre admin), Ctrl+Alt+Canc vero. Interruttore nelle impostazioni, password fissa di almeno 12 caratteri, password temporanea valida per una sessione. Installer NSIS per tutti gli utenti (in Programmi), niente più `.msi`. Non raggiunge la schermata di accesso dopo un riavvio (scelta).
- **FPS**: 3 fotogrammi in volo invece di 2 (prima ~40 fps tra due PC veri; misurato 29 → 45 fps con 30 ms di ritardo di conferma).
- **Registro accessi e sessioni attive**: chi, quando, da quale IP, con quale password, tentativi falliti; riquadro "IP sta controllando questo PC" con *Disconnetti*; intestazione "Controllato da remoto".
- **Versione e funzioni dell'host nel viewer**, con spiegazioni quando un pulsante non può funzionare.
- **Scelta del monitor** con più schermi (non provata con due schermi veri).
- **Modalità privacy** (Windows): schermo del PC remoto nero per chi è lì, visibile per il viewer.
- **File ricevuti controllati con SHA-256**.
- **Test**: `npm run test:host` (8 test di protocollo contro l'host vero); vettore CPace verificato tra Rust e JS; l'intera app supera clippy per Windows anche da Linux.
- **Da provare su Windows** (in ordine di importanza): disinstallare la 1.0.x e installare la nuova (va in Programmi); FPS in Bilanciata; blocco mouse/tastiera (ora il viewer dice cosa non va); oscuramento; servizio di sistema (attivazione con UAC, richiesta UAC e schermata di blocco da remoto, Ctrl+Alt+Canc, finestre admin); registro accessi e *Disconnetti*; aggiornamento e disinstallazione con il servizio attivo.

### 🟠 Miglioramenti importanti
1. **Servizio Windows con privilegi di sistema (opzione nelle impostazioni)**: scritto il 28/10 con i ruoli separati, da provare su Windows (vedi `pre-commit.md`). Restano fuori la schermata di accesso dopo un riavvio (servirebbe un ascoltatore di rete nel servizio, scartato per ora), le sessioni RDP e il cambio rapido utente (l'agente segue solo la sessione della console). Controlli di sicurezza: tutti fatti il 28/10 (il 4 senza firma del codice). Piano originale, priorità alta (27/10): senza, NovaDesk non dà il controllo completo del PC. Un servizio che gira come SYSTEM avvia l'host nella sessione dell'utente e lo sposta sul desktop attivo (`OpenInputDesktop` + `SetThreadDesktop`, anche `Winlogon`), come fa AnyDesk. Così si vedono e si cliccano la richiesta UAC, la schermata di blocco e il login, si controllano le finestre aperte come amministratore e Ctrl+Alt+Canc funziona (`SendSAS`). Da studiare: installazione e rimozione del servizio dall'installer, comunicazione servizio↔app, sicurezza (un processo SYSTEM raggiungibile dalla rete alza molto la posta: cifratura e password diventano ancora più critiche), cambio di utente e sessioni RDP.
   **Controlli di sicurezza prima di attivarlo** (decisi il 27/10; 1, 2 e 6 servono anche senza servizio, quindi vanno fatti per primi):
   1. Revisione di tutto ciò che si raggiunge senza password (handshake PAKE, pagine HTTP dell'host, limiti sui tentativi) e fuzzing dei messaggi pre-autenticazione.
   2. Password più rigida con il servizio attivo: lunghezza minima vera, niente accesso non presidiato con la sola password temporanea.
   3. Ruoli separati: il servizio SYSTEM è piccolo e non tocca la rete, avvia soltanto il processo di cattura e input nel desktop giusto.
   4. Installazione protetta: eseguibile del servizio in Program Files con permessi corretti (non sostituibile da un utente), poi firma del codice.
   5. Registro degli accessi visibile (chi, quando, da quale IP).
   6. `cargo audit` delle dipendenze.
2. **Host Windows**: con DXGI e codifica parallela arriva a ~50-57 fps a 1080p (vedi sopra). Per i 60 fps pieni ad Alta o con schermi 1440p/4K serve un encoder più veloce (libjpeg-turbo) o un codec video (H.264 via Media Foundation).
3. **Rilevamento mDNS anche su Android**: richiede un `MulticastLock` (piccolo plugin Kotlin); poi la sezione "Nella tua rete" anche nell'app.
4. **Decifratura nel worker** (o WebCrypto AES/ChaCha dove c'è un contesto sicuro) per alleggerire il main thread sui telefoni lenti.

### ✅ Trasferimento file (26/10/2026)
- **Protocollo** (`transfer.rs`, lato viewer `transfers.ts`): elenco cartelle, nuova cartella, invio e ricezione di file e cartelle a pezzi da 192 KB nel canale cifrato (`KIND_FILE` = 2). I file in arrivo hanno un nome temporaneo `.novadesk-part` fino alla fine; i nomi già presenti diventano `nome (1).ext`; i percorsi relativi con `..` o assoluti vengono rifiutati. Tutto è legato al permesso "trasferimento file" dell'host. Limite dei messaggi dal viewer portato a 2 MB (prima 64 KB: anche un testo lungo negli appunti faceva cadere la connessione).
- **Schermata File** (pulsante cartella nella barra): "Questo PC" e "PC remoto" con Invia/Ricevi, selezione multipla (Ctrl/Maiusc), doppio clic per entrare, percorso modificabile, file nascosti a scomparsa, avanzamento con velocità e annulla. Nel client web c'è solo il PC remoto con Carica/Scarica e trascinamento.
- **Trascinamento** di file sulla finestra del viewer: vanno nella cartella aperta nella schermata File, altrimenti sulla Scrivania del PC remoto.
- **Copia-incolla di file** (app desktop): Ctrl+V nel viewer con file copiati qui li invia in una cartella temporanea del PC remoto, li mette nei suoi appunti e poi inoltra Ctrl+V. File copiati sul PC remoto: fino a 20 MB arrivano da soli negli appunti di qui, oltre compare l'avviso "Copia anche qui". Le cartelle temporanee (`novadesk-appunti`) si cancellano dopo un giorno.
- **Verificato**: 17 prove di protocollo contro l'host vero (Node), 8 prove della schermata nel client web (Brave headless), schermata File nell'app vera (invio di cartella + file, ricezione), copia-incolla nei due sensi con l'host dentro Xephyr (appunti separati). **Non provato**: il pulsante "Copia anche qui" cliccato (stesso codice del recupero automatico, che funziona), il trascinamento dal file manager nell'app, l'incolla in Nautilus/Esplora risorse, Windows.

### ✅ Fatto il 26/10/2026 (oltre ai bug delle prime prove)
- **ID NovaDesk persistente**: generato al primo avvio e salvato in `settings.json`.
- **Client web nuovo**: stessa grafica e stesso viewer dell'app (tastiera, password fissa ricordata, pulsante tastiera). Verificato in Brave headless con telefono emulato contro l'host reale. Restano fuori, per i limiti di http:// in LAN, gli appunti condivisi e il rilevamento dei PC in rete.
- **Pulizia**: zero avvisi clippy; i test che catturano lo schermo o muovono il puntatore sono manuali (`--ignored`) e i test non scrivono più nelle impostazioni reali.

### 🟡 Funzioni nuove
1. ~~**Trasferimento file**~~: fatto il 26/10 (vedi sotto). Appunti condivisi: testo e file sull'app desktop; mancano Android, client web e immagini.
2. **Blocca mouse e tastiera del PC remoto** (Windows fatto il 27/10 con hook di basso livello, ma **il 28/10 su Windows non funziona affatto**: da capire, vedi segnalazioni del 28/10; Linux da fare) (richiesta del 26/10): interruttore nella barra del viewer che impedisce a chi sta davanti al PC remoto di muovere il mouse o scrivere mentre lo controlli (capita di contendersi il mouse con chi non sa che sei collegato). Va accompagnato da un avviso visibile sul PC remoto ("controllato da remoto, input bloccato") e si sblocca da solo quando la sessione finisce o cade. Fattibilità:
   - **Windows**: `BlockInput` (lo usa anche AnyDesk); serve che NovaDesk giri con privilegi adeguati, e Ctrl+Alt+Canc lo annulla sempre (è voluto da Windows, è la via d'uscita).
   - **Linux**: non c'è un'API standard. Con uinput/evdev si possono "prendere in esclusiva" tastiera e mouse fisici (`EVIOCGRAB`), ma serve il gruppo `input`; su GNOME Wayland da valutare se Mutter offre qualcosa.
3. **Modalità privacy** (Windows scritta il 28/10, vedi `pre-commit.md`, da provare; Linux da fare) (richiesta del 26/10): interruttore nella barra del viewer che oscura lo schermo del PC remoto per chi gli sta davanti, mentre tu continui a vederlo normalmente. Si abbina al blocco di mouse e tastiera (punto 2) e si disattiva da solo a fine sessione. Fattibilità:
   - **Windows**: finestra nera a tutto schermo sempre in primo piano, esclusa dalla cattura con `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` (Windows 10 2004 e successivi): il monitor mostra il nero, DXGI cattura il desktop sotto. È il metodo usato anche da altri programmi di controllo remoto.
   - **Linux (GNOME Wayland)**: da studiare. Una finestra sopra a tutto verrebbe catturata anche lei; spegnere il monitor (risparmio energetico) rischia di fermare anche la cattura. Possibile che su Linux arrivi più tardi o con limiti.
4. ~~**Rubrica connessioni**~~: fatta il 27/10 (vedi `pre-commit.md` finché non è committata), da provare nell'app vera e su Android. Richiesta originale (richiesta del 27/10): salvare un PC con un nome a scelta ("PC ufficio", "Mamma") e tenerlo fisso, separato dai recenti. Oggi i recenti (`devices.ts`) hanno solo indirizzo e credenziale e si fermano a 12, quindi i vecchi spariscono. Servono: rinomina, preferiti in cima, eliminazione, e la stessa cosa nell'app Android.
5. **Scorciatoie di sistema** (menu nella barra fatto il 27/10, vedi `pre-commit.md`; resta la cattura diretta dei tasti nell'app desktop) (richiesta del 27/10): Win+D, Win+E, Alt+Tab, Win da solo... vengono intercettate dal PC locale e non arrivano al remoto. Due strade: un menu "Scorciatoie" nella barra del viewer (funziona ovunque, anche su Android e web) e, nell'app desktop, la cattura della tastiera a livello basso quando il viewer ha il fuoco (hook `WH_KEYBOARD_LL` su Windows; su Linux GNOME l'inibizione delle scorciatoie per finestra).
6. ~~**Scelta del monitor**~~ con più schermi: fatta il 28/10 (vedi `pre-commit.md`), da provare con due schermi veri.
7. **Audio** dal PC remoto.
8. ~~**Codifica H.264**~~ fatta il 16/11 per le connessioni via Internet, con OpenH264 di Cisco scaricato a runtime (vedi `pre-commit.md`). Misura sullo scorrimento a schermo intero: circa 12 volte meno banda dei JPEG; via relay simulato 12,8 fps contro 6,3. Da fare dopo: encoder hardware (Media Foundation, VA-API) dietro la stessa interfaccia. Provato il 21/11 su host Windows vero (OneXPlayer 1S, 1280x800, NovaDesk Beta): codec scaricato da solo, flusso corretto; via relay vero (hotspot del telefono, ~120 ms) 34 fps a 130 KB/s contro 19 fps JPEG; la finestra di 6 fotogrammi in viaggio era il limite: portata a 12, sullo stesso relay il video sale a 54 fps a 175 KB/s (JPEG resta a 19-20 fps).
9. **Wayland non GNOME** (KDE, Sway): cattura e input via `xdg-desktop-portal` (ScreenCast + RemoteDesktop) invece del fallback lento.
10. ~~**Connessione via Internet**~~ (decisione del 28/10, prima versione fatta): con **iroh** (Rust, QUIC). Connessione diretta tra i due PC con NAT traversal; solo se non riesce si passa da un relay, che vede soltanto byte già cifrati dal PAKE. Relay: quelli pubblici gratuiti di n0 (senza garanzie) oppure uno personale indicato nelle impostazioni (Raspberry Pi, VM gratuita), il codice del relay è open source. Il progetto non gestisce né paga server propri. Il **client web resta solo LAN**. Scritto il 28/10 (vedi `pre-commit.md`): opzione "Raggiungibile via Internet" spenta di default, ID Internet lungo da copiare (scelta: niente ID corti, servirebbe un registro centrale). Da fare: prova con due reti vere (es. telefono in hotspot), app Android, QR code per l'ID.
11. **Controllare il telefono da PC** (Android come host): MediaProjection per lo schermo + servizio di accessibilità per l'input. Progetto a parte.
12. **Firma del codice** su Windows (niente avviso SmartScreen) e pubblicazione su store (Play Store, Flathub).
13. ~~**Richiesta di accesso sull'host**~~ (fatta il 28/10 come richiesta *senza* password con codice di verifica, più l'opzione "Chiedi conferma per ogni connessione"; idea originale): chi si collega con la password temporanea fa comparire sul PC remoto "Accetta / Rifiuta" con timeout; la password fissa resta per l'accesso non presidiato. Difende da chi si fa dettare la password al telefono.
14. **Wake-on-LAN dalla rubrica** (28/10): l'host annuncia il suo MAC via mDNS, la rubrica lo ricorda e può accendere il PC spento.
15. **Immagini negli appunti condivisi** (28/10): oggi passano solo testo e file.
16. **Chat** tra viewer e chi sta al PC remoto (28/10).
17. ~~**CI di soli test**~~ (fatta il 28/10, `test.yml`): `npm run test:host` + clippy Linux/Windows su un ramo, senza creare release, da far girare prima di ogni push su `main`.
18. **Decifratura nel worker** e **mDNS su Android**: vedi "Miglioramenti importanti".
19. **Blocco input e oscuramento su Linux** (28/10): `EVIOCGRAB` (serve il gruppo `input`); per l'oscuramento su GNOME Wayland da studiare.
