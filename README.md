<div align="center">

# 🚀 NovaDesk Ultra

**Controllo remoto veloce, gratuito e senza limiti: un unico eseguibile nativo in Rust.**

Condividi lo schermo del tuo PC e controllalo da un altro computer o direttamente dal browser dello smartphone.

[![Release](https://github.com/4cyber/NovaDesk/actions/workflows/release.yml/badge.svg)](https://github.com/4cyber/NovaDesk/actions/workflows/release.yml)
![Linux](https://img.shields.io/badge/Linux-x86__64-FCC624?logo=linux&logoColor=black)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?logo=windows&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-Tauri%20v2-CE422B?logo=rust&logoColor=white)
![React](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)

</div>

---

## ✨ Caratteristiche

- ♾️ **Nessun limite**: niente timer di sessione, niente popup di "uso commerciale", niente account.
- ⚡ **Streaming fino a 60 fps**: su GNOME Wayland usa la cattura nativa di Mutter tramite un client PipeWire integrato (buffer DMA-BUF, senza il limitatore di framerate di Mutter), con cursore incorporato e frame inviati solo quando lo schermo cambia.
- 📱 **App Android**: si collega con l'ID a 9 cifre, nella stessa rete o via Internet, oppure inquadrando il QR code mostrato dal PC.
- 🌐 **Accesso dal browser** (da accendere nelle Impostazioni): da qualsiasi telefono, tablet o PC basta aprire `http://<IP_DEL_PC>:7860`, senza installare nulla.
- 🖱️ **Mouse, tastiera e touch**: trackpad virtuale o touch diretto, scroll a due dita, tasti speciali (`Win`, `Ctrl+Alt+Canc`).
- 🎚️ **Profili di qualità**: *Alta / Bilanciata / Veloce*, modificabili durante la sessione.
- 🔐 **Accesso non presidiato**: password fissa (salvata solo come hash Argon2) per collegarsi a un PC senza nessuno davanti, con blocco dopo 5 tentativi errati.
- 🚀 **Avvio con il sistema e tray**: parte all'accesso, può restare nella tray e continua ad accettare connessioni a finestra chiusa.
- 📡 **Rilevamento automatico**: i PC con NovaDesk nella stessa rete compaiono da soli nella dashboard (mDNS), basta la password.
- 🔄 **Aggiornamenti automatici**: l'app avvisa quando esce una nuova versione e si aggiorna con un clic (pacchetti firmati).
- 🖥️ **Modalità server**: `novadesk --server` avvia solo l'host, senza finestra (ideale come servizio).
- 🪶 **Leggero**: pacchetto da ~3,5 MB, nessun runtime da installare (niente Python, niente Electron).

## 📥 Download

Scarica l'ultima versione dalla pagina **[Releases](https://github.com/4cyber/NovaDesk/releases/latest)**:

| Sistema | File |
| :--- | :--- |
| Ubuntu, Debian, Linux Mint, Pop!_OS, Zorin | `NovaDesk_x.y.z_amd64.deb` |
| Fedora, openSUSE, RHEL | `NovaDesk-x.y.z-1.x86_64.rpm` |
| Qualsiasi distro Linux | `NovaDesk_x.y.z_amd64.AppImage` |
| Windows 10 / 11 | `NovaDesk_x.y.z_x64-setup.exe` |

---

## 🐧 Installazione su Linux

> Requisiti: x86_64 con glibc ≥ 2.35 (Ubuntu 22.04+, Debian 12+, Fedora 36+, Mint 21+).

### Ubuntu / Debian / Mint (`.deb`)

```bash
sudo apt install ./NovaDesk_*_amd64.deb
```

Il pacchetto installa da solo tutte le dipendenze (WebKitGTK) e la regola udev per l'input.

### Fedora / openSUSE (`.rpm`)

```bash
sudo dnf install ./NovaDesk-*.x86_64.rpm
```

### AppImage (qualsiasi distro)

Non servono altri pacchetti:

```bash
chmod +x NovaDesk_*_amd64.AppImage
./NovaDesk_*_amd64.AppImage
```

### Input su X11 e su Wayland non-GNOME (uinput)

Su **GNOME Wayland** mouse e tastiera passano dall'API RemoteDesktop di Mutter: non serve nulla.
Su **X11, KDE, Sway** ecc. NovaDesk usa un dispositivo virtuale `/dev/uinput`. Il `.deb` installa già la regola; con AppImage o `.rpm` aggiungila a mano:

```bash
echo 'KERNEL=="uinput", SUBSYSTEM=="misc", MODE="0666", OPTIONS+="static_node=uinput"' \
  | sudo tee /lib/udev/rules.d/60-novadesk-uinput.rules
sudo modprobe uinput
sudo udevadm control --reload-rules && sudo udevadm trigger
```

> ⚠️ La regola rende `/dev/uinput` scrivibile da tutti gli utenti locali. Su macchine condivise valuta una regola più restrittiva (es. `GROUP="input", MODE="0660"` e aggiungi il tuo utente al gruppo `input`).

### Firewall

Se usi `ufw` o `firewalld`, apri la porta 7860:

```bash
sudo ufw allow 7860/tcp                                   # Ubuntu
sudo firewall-cmd --permanent --add-port=7860/tcp && sudo firewall-cmd --reload   # Fedora
```

Per il rilevamento automatico dei PC serve anche mDNS (UDP 5353), di solito già consentito:

```bash
sudo ufw allow 5353/udp                                   # Ubuntu
sudo firewall-cmd --permanent --add-service=mdns && sudo firewall-cmd --reload     # Fedora
```

### Compatibilità dello streaming

| Ambiente | Cattura schermo | Input |
| :--- | :--- | :--- |
| GNOME Wayland | ✅ Nativa Mutter + PipeWire (veloce) | ✅ Mutter RemoteDesktop |
| X11 (qualsiasi DE) | 🟡 xcap (più lenta) | ✅ uinput / XTest |
| KDE / Sway Wayland | 🟡 xcap tramite portale (lenta) | ✅ uinput |
| Windows 10 / 11 | ✅ DXGI Desktop Duplication (fallback GDI) | ✅ SendInput |

## 🪟 Installazione su Windows

Esegui l'installer `.exe`: installa NovaDesk in *Programmi* per tutti gli utenti, quindi chiede i permessi di amministratore. Note:
- L'eseguibile non è firmato: SmartScreen mostra un avviso, clicca su *Ulteriori informazioni → Esegui comunque*.
- Al primo avvio Windows chiede di consentire NovaDesk nel firewall (porta 7860 e rilevamento in rete): accetta per le reti private.
- Senza il **servizio di sistema** (vedi *Impostazioni*) la richiesta di amministratore (UAC) e la schermata di blocco non si vedono da remoto, le finestre aperte come amministratore non si controllano e `Ctrl+Alt+Canc` viene ignorato.

---

## 📱 App Android

Scarica `NovaDesk_*_android.apk` dalla Release e installalo (Android 7 o successivo; serve consentire l'installazione da origini sconosciute). L'app serve a **controllare un PC** dal telefono: inserisci indirizzo e password come nell'app desktop. Il tocco funziona da trackpad (trascina per muovere, tocca per cliccare, tieni premuto per il tasto destro, due dita per scorrere) o da tocco diretto; il pulsante tastiera nella barra apre la tastiera del telefono. Il telefono non può (ancora) essere controllato da un PC.

---

## 🎮 Utilizzo

1. **Sul PC da controllare** avvia NovaDesk: la colonna *Questo dispositivo* mostra ID, indirizzo e password temporanea.
2. **Dall'altro dispositivo**:
   - con l'app NovaDesk: inserisci ID (o indirizzo) e password in *Connetti a un computer*; se lasci vuota la password, *Connetti* te la chiede, con la scelta *Chiedi di accettare* per collegarti senza;
   - con l'app Android: puoi anche toccare **QR** e inquadrare il codice nella colonna a sinistra del PC: ID, indirizzo e password si compilano da soli;
   - dal browser, se sul PC è acceso *Client web nel browser*: apri `http://<IP_DEL_PC>:7860` e inserisci la password (il browser non la riceve mai in automatico).
3. Durante la sessione, la barra in alto (si nasconde da sola: porta il mouse sul bordo superiore per riaprirla, o fissala con la puntina) mostra FPS e risoluzione e permette di cambiare qualità, modalità touch, schermo intero e tasti speciali.

### ⚙️ Impostazioni

Dall'icona a ingranaggio in alto a destra:

- **Avvia con il sistema**: crea la voce di avvio automatico (`~/.config/autostart` su Linux, registro su Windows).
- **All'avvio automatico resta nella tray**: all'accesso NovaDesk non apre la finestra.
- **Chiudendo la finestra resta nella tray** (attivo di default): il PC resta raggiungibile; per uscire usa *Esci* dal menu dell'icona. Riaprire NovaDesk dal menu delle applicazioni mostra la finestra già in esecuzione.
- **Visibile nella rete** (attivo di default): annuncia questo PC agli altri NovaDesk della rete via mDNS (`_novadesk._tcp`) con nome, ID, sistema operativo e porta, mai la password. Se lo disattivi, il PC non compare nelle liste ma resta raggiungibile con l'indirizzo.
- **Accesso non presidiato**: una password fissa valida insieme a quella temporanea. È salvata come hash in `~/.config/novadesk/settings.json` (`%APPDATA%\novadesk\settings.json` su Windows, cifrato con DPAPI) e vale anche per `novadesk --server`. Dopo 5 tentativi sbagliati un indirizzo è bloccato per un minuto.
- Nella barra del viewer: **Blocca mouse e tastiera** e **Oscura lo schermo** del PC remoto (solo con host Windows): chi è davanti al PC non può interferire né vedere; tutto torna normale a fine sessione.
- **Richieste di accesso**: chi non ha la password può chiedere di collegarsi con *Chiedi di accettare*; sul PC compare *Accetta / Rifiuta* con un codice di verifica di 6 cifre, uguale sui due schermi. Opzione *Chiedi conferma per ogni connessione* (spenta) per chiedere l'Accetta anche a chi ha la password.
- **Sessioni solo file: solo scaricare** (spenta): chi si collega per i soli file può prendere file da questo PC ma non mandarne né creare cartelle.
- **Client web nel browser** (spento): serve la pagina `http://<IP_DEL_PC>:7860` per collegarsi da un browser senza app. La pagina arriva senza HTTPS: accendilo solo su reti di cui ti fidi.
- **Accesso via Internet** (spento di default): vedi *Connessione via Internet*.
- **Registro accessi**: chi si è collegato (o ha sbagliato password), quando, da quale indirizzo e con quale password. Mentre qualcuno controlla il PC, la schermata principale lo mostra con il pulsante *Disconnetti*.
- **Servizio di sistema** (solo Windows, sezione *Controllo completo*): chi si collega vede e controlla anche la richiesta di amministratore (UAC), la schermata di blocco e le finestre aperte come amministratore, e `Ctrl+Alt+Canc` funziona. Attivarlo chiede i permessi di amministratore e richiede una password fissa di almeno 12 caratteri; finché è attivo, la password temporanea vale per una sola sessione. Non rende raggiungibile la schermata di accesso dopo un riavvio o un logout (serve un utente collegato con NovaDesk aperto).

Su GNOME l'icona nella tray richiede l'estensione *AppIndicator* (già presente su Ubuntu e Zorin).

### 🔄 Aggiornamenti

All'avvio (e poi ogni 6 ore) l'app controlla le Release di GitHub. Se c'è una versione nuova compare un avviso con *Aggiorna e riavvia*: non si installa mai da sola, per non interrompere una sessione remota in corso. Gli aggiornamenti sono firmati e l'app rifiuta pacchetti con firma non valida.

- **Windows** (installer `.exe`) e **AppImage**: aggiornamento diretto (su Windows conferma come amministratore).
- **`.deb` / `.rpm`**: l'installazione chiede la password di amministratore.
- La modalità `--server` non si aggiorna da sola.

### 🖥️ Modalità server (senza interfaccia)

```bash
novadesk --server                         # password casuale, mostrata a terminale
novadesk --server --password segreta      # password fissa
novadesk --server --port 9000             # porta diversa da 7860
NOVADESK_PASSWORD=segreta novadesk --server   # password da variabile (non visibile in `ps`)
novadesk --help
```

La modalità server cattura comunque la **sessione grafica attiva**: serve un desktop avviato (anche con login automatico). Il binario richiede le librerie di WebKitGTK installate, anche se la finestra non viene aperta.

<details>
<summary><b>Avvio automatico con systemd (servizio utente)</b></summary>

Crea `~/.config/systemd/user/novadesk.service`:

```ini
[Unit]
Description=NovaDesk host server
After=graphical-session.target
PartOf=graphical-session.target

[Service]
Environment=NOVADESK_PASSWORD=cambiami
ExecStart=/usr/bin/novadesk --server
Restart=on-failure

[Install]
WantedBy=graphical-session.target
```

Poi:

```bash
systemctl --user daemon-reload
systemctl --user enable --now novadesk
journalctl --user -u novadesk -f    # log
```

Il servizio deve vedere le variabili della sessione grafica (`XDG_SESSION_TYPE`, `WAYLAND_DISPLAY`/`DISPLAY`, `DBUS_SESSION_BUS_ADDRESS`). GNOME le esporta di solito a systemd; se lo streaming non parte, aggiungi `Environment=XDG_SESSION_TYPE=wayland` (o `x11`).

</details>

### 🌍 Connessione via Internet

Di default NovaDesk funziona **solo nella rete locale**. Per raggiungere un PC da un'altra rete, sul PC da controllare apri *Impostazioni → Accesso via Internet* e attiva **Raggiungibile via Internet**. Da quel momento basta il suo **ID NovaDesk a 9 cifre** con la password, da qualsiasi rete. Nelle stesse impostazioni c'è anche l'**ID Internet** lungo (64 caratteri), con link e QR: non si può falsificare, e serve se l'ID breve non viene trovato.

- **Niente porte da aprire sul router e niente server del progetto.** I due PC si collegano direttamente attraverso i NAT quando possono ([iroh](https://www.iroh.computer/), QUIC). Se non ci riescono, il traffico passa da un relay: di default quelli pubblici e gratuiti di n0, oppure un **relay personale** (Raspberry Pi, VM gratuita...) indicato nelle impostazioni.
- **Il relay vede solo dati cifrati**: la password e la cifratura sono le stesse della rete locale (vedi *Sicurezza*).
- L'ID Internet resta sempre lo stesso, anche spegnendo e riaccendendo l'opzione: cambia solo se cancelli le impostazioni di NovaDesk.
- Funziona con le app desktop e con l'app Android; il client web nel browser resta solo per la rete locale.

In alternativa, senza attivare nulla: [Tailscale](https://tailscale.com/) (VPN mesh gratuita) su entrambi i PC, poi usa l'IP Tailscale come in LAN. **Non aprire la porta 7860 sul router.**

---

## 🔒 Sicurezza

- **La password non viaggia mai in rete.** App e browser si autenticano con un PAKE (CPace su ristretto255): entrambi i lati dimostrano di conoscere la password e ne ricavano una chiave di sessione nuova a ogni connessione. Chi intercetta il traffico non ottiene nulla su cui tentare la password offline, e un falso host in mezzo viene scoperto (con una password: per le richieste senza password vedi [SECURITY.md](SECURITY.md)).
- **Tutto il traffico è cifrato** (ChaCha20-Poly1305): schermo, mouse e tastiera. Messaggi alterati o ripetuti chiudono la sessione.
- **Tentativi limitati**: 5 password sbagliate in un minuto bloccano quell'indirizzo (un intero prefisso IPv6 /64 conta come un indirizzo) e oltre 30 in un minuto, da qualsiasi indirizzo, bloccano tutti i nuovi tentativi. Questi limiti globali valgono separatamente per la rete locale e per Internet, così chi prova da Internet non blocca chi si collega dalla LAN. Al massimo 32 connessioni per ciascuna delle due vie possono essere in attesa di autenticazione, e quelle che non si autenticano entro 10 s vengono chiuse.
- **Servizio di sistema (Windows) a ruoli separati**: la parte che gira come SYSTEM non comunica in rete. Avvia soltanto un agente nella sessione dell'utente che cattura lo schermo e invia l'input sul desktop attivo, e risponde solo all'app NovaDesk installata in *Programmi* nella stessa sessione (named pipe locale con permessi limitati all'utente). La rete resta all'app, che gira con i permessi dell'utente: un errore nel codice di rete non dà mai i privilegi di sistema. Il servizio si installa solo da *Programmi*, dove un utente normale non può sostituire i file.
- **La password temporanea** è visibile solo sul PC host (mai inviata ad altri dispositivi). **La password fissa** è salvata solo come hash Argon2.
- **Limiti noti**: cosa NovaDesk non protegge ancora, e come segnalare una vulnerabilità, è in [SECURITY.md](SECURITY.md).
- **Richieste senza password con codice a 6 cifre a prova di intermediario**: il codice nasce da un impegno preso prima di conoscere il contributo dell'altro lato (come Bluetooth e ZRTP), quindi chi sta in mezzo non può farlo coincidere sui due schermi.
- **Client web spento di default**: la pagina `http://IP:7860` arriva in HTTP e chi controlla attivamente la rete potrebbe modificarla. Si accende nelle Impostazioni; contro l'intercettazione passiva è protetta come l'app.

## 🛠️ Compilare dai sorgenti

### Prerequisiti

- **Rust** stabile ≥ 1.85 (`curl https://sh.rustup.rs -sSf | sh`)
- **Node.js** ≥ 22 con npm
- Librerie di sviluppo di sistema:

```bash
# Ubuntu / Debian / Mint
sudo apt install build-essential curl wget file pkg-config libssl-dev \
  libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev \
  libpipewire-0.3-dev libspa-0.2-dev libclang-dev libdbus-1-dev libgbm-dev libegl1-mesa-dev \
  libwayland-dev libxcb1-dev libxcb-randr0-dev libxrandr-dev libudev-dev

# Fedora
sudo dnf group install c-development
sudo dnf install curl wget file openssl-devel webkit2gtk4.1-devel libappindicator-gtk3-devel \
  librsvg2-devel libxdo-devel pipewire-devel clang-devel dbus-devel mesa-libgbm-devel \
  mesa-libEGL-devel wayland-devel libxcb-devel libXrandr-devel systemd-devel

# Arch / Manjaro
sudo pacman -S --needed base-devel curl wget file openssl webkit2gtk-4.1 libappindicator-gtk3 \
  librsvg xdotool pipewire clang dbus mesa wayland libxcb libxrandr
```

Su **Windows** servono [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (carico di lavoro *Sviluppo di applicazioni desktop con C++*) e WebView2 (già presente in Windows 10/11).

### Build Android

Servono JDK 17, Android SDK (platform 36, build-tools 36) e NDK 28.2, più i target Rust:

```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
export JAVA_HOME=... ANDROID_HOME=... NDK_HOME=$ANDROID_HOME/ndk/28.2.13676358
cd client
npm run tauri android build -- --apk --target aarch64
```

Per un APK di release firmato crea `client/src-tauri/gen/android/keystore.properties` (escluso da git) con `storeFile`, `password` e `keyAlias`; in CI la chiave arriva dai secret `NOVADESK_ANDROID_KEYSTORE_BASE64` e `NOVADESK_ANDROID_KEYSTORE_PASSWORD`.

### Build

```bash
git clone https://github.com/4cyber/NovaDesk.git
cd NovaDesk/client
npm install

npm run tauri dev       # sviluppo con hot reload
npm run tauri build     # pacchetti in client/src-tauri/target/release/bundle/
npm run tauri build -- --bundles deb   # solo un formato

cd src-tauri && cargo test --lib       # test
```

Variabili utili per il debug:
- `NOVADESK_PW_SHM=1`: cattura GNOME Wayland in memoria condivisa invece che DMA-BUF.

---

## 📦 Release automatiche

Ogni push su `main` avvia la GitHub Action [`release.yml`](.github/workflows/release.yml), che compila Linux (Ubuntu 22.04) e Windows e pubblica una nuova Release con tutti i pacchetti.

- La versione è `MAJOR.MINOR` da `client/src-tauri/tauri.conf.json` più il primo numero di patch libero tra i tag esistenti (`v1.0.0`, poi `v1.0.1`, ...).
  Per passare alla serie `1.1.x` cambia `"version"` in `1.1.0`: la prima release sarà `v1.1.0`.
- I pacchetti vengono firmati per l'aggiornamento automatico con la chiave nei secret del repo (`TAURI_SIGNING_PRIVATE_KEY` e `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`); la Action pubblica anche `latest.json`, letto dalle app installate.
- I push che toccano solo documentazione (`*.md`) o `.gitignore` non avviano la build.
- Si può anche lanciare a mano da *Actions → Release → Run workflow*.

## 🗂️ Struttura del progetto

```
NovaDesk/
├── client/                    App desktop (Tauri v2 + React 19 + TypeScript)
│   ├── src/                   Interfaccia React (Dashboard, RemoteViewer, ...)
│   └── src-tauri/src/
│       ├── lib.rs             Avvio GUI / modalità --server
│       ├── server.rs          Server HTTP + WebSocket (Axum), streaming e controllo di flusso
│       ├── screencast.rs      Cattura nativa GNOME Wayland (Mutter + PipeWire)
│       ├── input.rs           Iniezione input (Mutter RemoteDesktop, uinput, enigo)
│       └── agent.rs           Windows: client dell'agente del servizio di sistema
├── service/                   Servizio di sistema Windows (novadesk-service.exe, SYSTEM, senza rete)
├── static/                   Client web per browser/smartphone (servito dall'host,
│                              generato da client/src/WebApp.tsx con npm run build:web)
├── .github/workflows/         Build e release automatiche
└── PROJECT_STATUS.md          Stato del progetto, decisioni e roadmap
```

## 🗺️ Roadmap

- [ ] App Android (Tauri mobile)
- [ ] Connessione via Internet senza VPN (rendezvous / WebRTC)
- [x] Connessione cifrata (PAKE + ChaCha20-Poly1305)
- [ ] Appunti e trasferimento file
- [ ] Encoder video (H.264) al posto del MJPEG

Dettagli e note tecniche in [`PROJECT_STATUS.md`](PROJECT_STATUS.md).

## 📄 Licenza

NovaDesk è software libero: puoi usarlo, studiarlo, modificarlo e ridistribuirlo
secondo i termini della [GNU General Public License](LICENSE), versione 3 o
(a tua scelta) qualsiasi versione successiva. Chi distribuisce una versione
modificata deve rilasciarne anche il codice sorgente con la stessa licenza.
