<div align="center">

# NovaDesk

**Controllo remoto libero, cifrato e senza account.**

Controlla un PC Linux o Windows da un altro PC o dal telefono, nella stessa rete o via Internet,<br>
con un ID di 9 cifre e una password. Senza server del progetto, senza limiti di tempo e senza abbonamenti.

[![Release](https://github.com/4cyber/NovaDesk/actions/workflows/release.yml/badge.svg)](https://github.com/4cyber/NovaDesk/actions/workflows/release.yml)
[![Ultima versione](https://img.shields.io/github/v/release/4cyber/NovaDesk?label=versione)](https://github.com/4cyber/NovaDesk/releases/latest)
[![Download](https://img.shields.io/github/downloads/4cyber/NovaDesk/total?label=download&color=brightgreen)](https://github.com/4cyber/NovaDesk/releases)
[![Licenza GPL-3.0](https://img.shields.io/badge/licenza-GPL--3.0--or--later-blue)](LICENSE)
![Linux](https://img.shields.io/badge/Linux-x86__64-FCC624?logo=linux&logoColor=black)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?logo=windows&logoColor=white)
![Android](https://img.shields.io/badge/Android-7%2B-3DDC84?logo=android&logoColor=white)

**[⬇️ Scarica](https://github.com/4cyber/NovaDesk/releases/latest)** · [🌐 Sito](https://4cyber.github.io/NovaDesk/) · [Come si usa](#-come-si-usa) · [Via Internet](#-via-internet) · [Sicurezza](#-sicurezza) · [Compilare](#%EF%B8%8F-compilare-dai-sorgenti)

</div>

---

## ✨ Perché NovaDesk

- 🆓 **Libero davvero**: software libero (GPL-3.0), nessun account, nessun timer di sessione, nessun avviso di "uso commerciale".
- 🌍 **Funziona anche via Internet senza aprire porte**: collegamento diretto tra i due dispositivi attraverso i NAT ([iroh](https://www.iroh.computer/), QUIC). Se non si può, passa da un relay che vede solo dati cifrati. Non esiste un server di NovaDesk.
- 🔐 **La password non viaggia mai**: autenticazione PAKE (CPace) e traffico cifrato con ChaCha20-Poly1305, in rete locale come via Internet.
- ⚡ **Fluido**: video H.264 adattivo, fino a 60 fps in rete locale. La qualità scende e risale da sola quando la rete cambia.
- 🪶 **Leggero**: un eseguibile nativo in Rust (Tauri), installer di pochi MB, niente Electron né runtime da installare.

## 🧰 Cosa fa

| | |
| :--- | :--- |
| 🖱️ **Controllo completo** | Mouse, tastiera, tasti speciali (`Win`, `Ctrl+Alt+Canc`), scelta del monitor sui PC con più schermi |
| 📋 **Appunti condivisi** | Il testo copiato su un PC si incolla sull'altro, nei due sensi |
| 📁 **Trasferimento file** | Trascina i file nella finestra per inviarli, oppure apri il gestore file. C'è anche la modalità *Solo file*, senza schermo |
| 📱 **App Android** | Controlla un PC dal telefono: tocco breve = clic, tocco lungo = clic destro, due dita per scorrere. Si collega inquadrando il QR del PC |
| 🙋 **Richieste di accesso** | Chi non ha la password può chiedere di entrare. Sul PC compare *Accetta / Rifiuta* con un codice di 6 cifre da confrontare |
| 🔑 **Accesso non presidiato** | Password fissa, salvata solo come hash Argon2, per raggiungere un PC senza nessuno davanti |
| 🕶️ **Privacy** (host Windows) | Oscura lo schermo del PC e blocca mouse e tastiera locali durante la sessione |
| 🛡️ **Servizio di sistema** (Windows) | Controlla anche la richiesta di amministratore (UAC), la schermata di blocco e le finestre da amministratore |
| 📡 **Rilevamento in rete** | I PC con NovaDesk nella stessa rete compaiono da soli (mDNS) |
| 🔄 **Aggiornamenti firmati** | L'app avvisa quando c'è una nuova versione e si aggiorna con un clic |
| 🌐 **Client web** (facoltativo) | Collegati da un browser qualsiasi della rete locale, senza installare nulla |
| 🖥️ **Modalità server** | `novadesk --server` avvia solo l'host, senza finestra |

## 📥 Download

Scarica l'ultima versione dalla pagina **[Releases](https://github.com/4cyber/NovaDesk/releases/latest)**:

| Sistema | File |
| :--- | :--- |
| Windows 10 / 11 | `NovaDesk_x.y.z_x64-setup.exe` |
| Ubuntu, Debian, Linux Mint, Pop!_OS, Zorin | `NovaDesk_x.y.z_amd64.deb` |
| Fedora, openSUSE, RHEL | `NovaDesk-x.y.z-1.x86_64.rpm` |
| Qualsiasi distro Linux | `NovaDesk_x.y.z_amd64.AppImage` |
| Android 7+ (solo per controllare un PC) | `NovaDesk_x.y.z_android.apk` |

Le novità di ogni versione sono nell'app (*Novità*) e nella pagina della Release.

---

## 🎮 Come si usa

1. **Sul PC da controllare** apri NovaDesk: la colonna *Questo dispositivo* mostra l'**ID a 9 cifre**, l'indirizzo, la **password temporanea** e un QR.
2. **Dall'altro dispositivo** scrivi l'ID in *Connetti a un computer* e premi **Connetti**: NovaDesk chiede la password (temporanea o fissa). Senza password puoi scegliere *Chiedi di accettare*, e chi è al PC risponde con *Accetta / Rifiuta*.
   - **Dal telefono**: tocca **QR** e inquadra il codice del PC. ID e password si compilano da soli.
   - **Dal browser**, se sul PC è acceso *Client web nel browser*: apri `http://<IP_DEL_PC>:7860`.
3. **Durante la sessione** la barra in alto mostra FPS e risoluzione e permette di cambiare qualità e monitor, inviare file, oscurare lo schermo remoto e usare i tasti speciali. Si nasconde da sola: porta il mouse sul bordo superiore per riaprirla, o fissala con la puntina.

Il pulsante **File** accanto a *Connetti* apre una sessione *Solo file*: niente schermo né input, solo il trasferimento (e molta meno banda).

## 🌍 Via Internet

Di default NovaDesk funziona **solo nella rete locale**. Per raggiungere un PC da fuori, su quel PC apri *Impostazioni → Accesso via Internet* e attiva **Raggiungibile via Internet**. Da quel momento bastano l'**ID a 9 cifre** e la password, da qualsiasi rete e anche dall'app Android.

- **Niente porte da aprire sul router e niente server del progetto.** I due dispositivi si collegano direttamente quando possono. Altrimenti il traffico passa da un relay: di default quelli pubblici e gratuiti di [n0](https://n0.computer/), oppure un **relay personale** (Raspberry Pi, VM gratuita...) da indicare nelle impostazioni.
- **Il relay vede solo dati cifrati**: password e cifratura sono le stesse della rete locale.
- L'ID a 9 cifre si trova tramite un record firmato pubblicato su pkarr. Nelle impostazioni c'è anche l'**ID Internet** lungo (64 caratteri), che non si può falsificare: serve se l'ID breve non viene trovato.
- Il client web nel browser resta solo per la rete locale.

In alternativa, senza attivare nulla: una VPN come [Tailscale](https://tailscale.com/) su entrambi i dispositivi, poi usa l'IP della VPN come in rete locale. **Non aprire la porta 7860 sul router.**

## 🔒 Sicurezza

- **La password non viaggia mai in rete.** App e browser si autenticano con un PAKE (CPace su ristretto255): i due lati dimostrano di conoscere la password e ne ricavano una chiave nuova a ogni connessione. Chi intercetta il traffico non ottiene nulla da provare offline, e un falso host in mezzo viene scoperto.
- **Tutto il traffico è cifrato** (ChaCha20-Poly1305): schermo, input, appunti e file. Messaggi alterati o ripetuti chiudono la sessione.
- **Richieste senza password a prova di intermediario**: il codice di 6 cifre nasce da un impegno preso prima di conoscere il contributo dell'altro lato (come Bluetooth e ZRTP), quindi chi sta in mezzo non può farlo coincidere sui due schermi.
- **Tentativi limitati**: 5 password sbagliate in un minuto bloccano quell'indirizzo, e oltre 30 in un minuto, da qualsiasi indirizzo, sospendono i nuovi tentativi (separatamente per rete locale e Internet). Le connessioni che non si autenticano entro 10 s vengono chiuse.
- **Segreti protetti**: la password fissa è salvata solo come hash Argon2. Su Windows i segreti nelle impostazioni sono cifrati con DPAPI. La password temporanea non lascia mai il PC host.
- **Servizio di sistema a ruoli separati** (Windows): la parte che gira come SYSTEM non comunica in rete. Avvia solo un agente nella sessione dell'utente e risponde solo all'app installata in *Programmi*: un errore nel codice di rete non dà mai i privilegi di sistema.
- **File**: le cartelle di configurazione di NovaDesk e i percorsi di rete (UNC) non sono raggiungibili da remoto. Le sessioni *Solo file* possono essere limitate al solo scaricare.
- **Client web spento di default**: la pagina arriva in HTTP, quindi chi controlla attivamente la rete potrebbe modificarla. Accendilo solo su reti di cui ti fidi.
- **Aggiornamenti firmati**, e la libreria H.264 di Cisco (scaricata dal sito di Cisco al primo uso) viene verificata con il suo SHA-256 prima di caricarla.

Cosa NovaDesk non protegge ancora, e **come segnalare una vulnerabilità** in privato: [SECURITY.md](SECURITY.md).

---

## 🪟 Installazione su Windows

Esegui l'installer `.exe`: installa NovaDesk in *Programmi* per tutti gli utenti, quindi chiede i permessi di amministratore.

- L'eseguibile non è firmato con un certificato commerciale: SmartScreen mostra un avviso, clicca su *Ulteriori informazioni → Esegui comunque*.
- Al primo avvio Windows chiede di consentire NovaDesk nel firewall (porta 7860 e rilevamento in rete): accetta per le reti private.
- Senza il **servizio di sistema** (*Impostazioni → Controllo completo*) la richiesta di amministratore (UAC) e la schermata di blocco non si vedono da remoto, le finestre aperte come amministratore non si controllano e `Ctrl+Alt+Canc` viene ignorato.

## 🐧 Installazione su Linux

> Requisiti: x86_64 con glibc ≥ 2.35 (Ubuntu 22.04+, Debian 12+, Fedora 36+, Mint 21+).

```bash
sudo apt install ./NovaDesk_*_amd64.deb          # Ubuntu / Debian / Mint (installa anche le dipendenze e la regola udev)
sudo dnf install ./NovaDesk-*.x86_64.rpm         # Fedora / openSUSE
chmod +x NovaDesk_*_amd64.AppImage && ./NovaDesk_*_amd64.AppImage   # qualsiasi distro
```

| Ambiente | Cattura schermo | Input |
| :--- | :--- | :--- |
| GNOME Wayland | ✅ Nativa Mutter + PipeWire, senza limite di framerate | ✅ Mutter RemoteDesktop |
| X11 (qualsiasi desktop) | ✅ Memoria condivisa MIT-SHM | ✅ uinput / XTest |
| KDE / Sway Wayland | 🟡 Fallback lento | ✅ uinput |
| Windows 10 / 11 | ✅ DXGI Desktop Duplication (riserva GDI) | ✅ SendInput |

Su GNOME l'icona nella tray richiede l'estensione *AppIndicator* (già presente su Ubuntu e Zorin).

<details>
<summary><b>Input su X11 e Wayland non GNOME (uinput)</b></summary>

Su **GNOME Wayland** mouse e tastiera passano dall'API RemoteDesktop di Mutter: non serve nulla.
Su **X11, KDE, Sway** ecc. NovaDesk usa un dispositivo virtuale `/dev/uinput`. Il `.deb` installa già la regola; con AppImage o `.rpm` aggiungila a mano:

```bash
echo 'KERNEL=="uinput", SUBSYSTEM=="misc", MODE="0666", OPTIONS+="static_node=uinput"' \
  | sudo tee /lib/udev/rules.d/60-novadesk-uinput.rules
sudo modprobe uinput
sudo udevadm control --reload-rules && sudo udevadm trigger
```

> ⚠️ La regola rende `/dev/uinput` scrivibile da tutti gli utenti locali. Su macchine condivise valuta una regola più restrittiva (es. `GROUP="input", MODE="0660"` e aggiungi il tuo utente al gruppo `input`).

</details>

<details>
<summary><b>Firewall (ufw / firewalld)</b></summary>

Per la rete locale apri la porta 7860 e, per il rilevamento automatico dei PC, mDNS (UDP 5353, di solito già consentito):

```bash
sudo ufw allow 7860/tcp && sudo ufw allow 5353/udp                     # Ubuntu
sudo firewall-cmd --permanent --add-port=7860/tcp \
  && sudo firewall-cmd --permanent --add-service=mdns && sudo firewall-cmd --reload   # Fedora
```

La connessione via Internet non richiede porte aperte.

</details>

## 📱 App Android

Installa `NovaDesk_*_android.apk` dalla Release (Android 7 o successivo; serve consentire l'installazione da origini sconosciute). L'app serve a **controllare un PC**: inserisci l'ID a 9 cifre o tocca **QR** e inquadra il codice del PC. Il tocco funziona da trackpad (trascina per muovere, tocco breve per il clic, tocco lungo per il clic destro, due dita per scorrere) o da tocco diretto. Il pulsante tastiera nella barra apre la tastiera del telefono. Il telefono non può (ancora) essere controllato da un PC.

---

## ⚙️ Impostazioni

Dall'icona a ingranaggio in alto a destra:

- **Avvio con il sistema** e **resta nella tray**: NovaDesk parte all'accesso e, chiudendo la finestra, resta raggiungibile (per uscire usa *Esci* dal menu dell'icona). Chiudendo la finestra le sessioni che stai controllando vengono chiuse.
- **Visibile nella rete**: annuncia questo PC agli altri NovaDesk della rete via mDNS (`_novadesk._tcp`) con nome, ID, sistema e porta, mai la password.
- **Accesso non presidiato**: una password fissa valida insieme a quella temporanea; vale anche per `novadesk --server`.
- **Richieste di accesso**: *Chiedi conferma per ogni connessione* (spenta) chiede l'*Accetta* anche a chi ha la password.
- **Sessioni solo file: solo scaricare** (spenta): chi si collega per i soli file può prendere file da questo PC ma non mandarne.
- **Client web nel browser** (spento) e **Accesso via Internet** (spento): vedi sopra.
- **Registro accessi**: chi si è collegato (o ha sbagliato password), quando e da dove. Mentre qualcuno controlla il PC, la schermata principale lo mostra con il pulsante *Disconnetti*.
- **Servizio di sistema** (Windows, *Controllo completo*): richiede una password fissa di almeno 12 caratteri; finché è attivo, la password temporanea vale per una sola sessione. Non rende raggiungibile la schermata di accesso dopo un riavvio o un logout (serve un utente collegato con NovaDesk aperto).

Le impostazioni stanno in `~/.config/novadesk/settings.json` (`%APPDATA%\novadesk\settings.json` su Windows).

### 🔄 Aggiornamenti

All'avvio (e poi ogni 6 ore) l'app controlla le Release di GitHub. Se c'è una versione nuova compare *Aggiorna e riavvia*: non si installa mai da sola, per non interrompere una sessione in corso. I pacchetti con firma non valida vengono rifiutati. Su Windows e con l'AppImage l'aggiornamento è diretto; con `.deb` / `.rpm` chiede la password di amministratore. La modalità `--server` non si aggiorna da sola.

### 🖥️ Modalità server (senza interfaccia)

```bash
novadesk --server                             # password casuale, mostrata a terminale
NOVADESK_PASSWORD=segreta novadesk --server   # password fissa (non visibile in `ps`)
novadesk --server --port 9000                 # porta diversa da 7860
novadesk --help
```

La modalità server cattura la **sessione grafica attiva**: serve un desktop avviato (anche con login automatico).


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

---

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


---

## 📦 Release automatiche

Ogni push su `main` avvia [`release.yml`](.github/workflows/release.yml): compila Linux, Windows e Android e pubblica una nuova Release. Il lavoro in corso sta sul ramo `beta`, che produce una "NovaDesk Beta" installabile accanto alla versione normale (negli Artifacts delle Actions, senza Release).

- La versione è `MAJOR.MINOR` da `client/src-tauri/tauri.conf.json` più il primo numero di patch libero tra i tag esistenti.
- I pacchetti sono firmati per l'aggiornamento automatico con la chiave nei secret del repo (`TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`); la Action pubblica anche `latest.json`, letto dalle app installate.
- I push che toccano solo documentazione (`*.md`) non avviano la build.

## 🗂️ Struttura del progetto

```
NovaDesk/
├── client/                    App (Tauri v2 + React 19 + TypeScript), desktop e Android
│   ├── src/                   Interfaccia: Dashboard, RemoteViewer, FileManager, Settings, secure/ (PAKE e canale cifrato)
│   └── src-tauri/src/
│       ├── server.rs          Host: HTTP + WebSocket (Axum), streaming e controllo di flusso
│       ├── secure.rs          CPace, ChaCha20-Poly1305, codice delle richieste
│       ├── internet.rs        Connessione via Internet (iroh, ID a 9 cifre via pkarr)
│       ├── video.rs           Encoder H.264 (OpenH264 di Cisco, scaricato a runtime)
│       ├── transfer.rs        Trasferimento file
│       ├── dxgi.rs, pwcapture.rs, x11capture.rs   Cattura schermo (Windows, GNOME Wayland, X11)
│       ├── input.rs           Iniezione input (Mutter RemoteDesktop, uinput, SendInput)
│       ├── settings.rs        Impostazioni (hash Argon2, DPAPI su Windows)
│       └── desktop.rs, mobile.rs   Comandi dell'app desktop e Android
├── service/                   Servizio di sistema Windows (SYSTEM, senza rete) e agente di sessione
├── static/                   Client web per il browser (generato da client/src/WebApp.tsx)
└── .github/workflows/         Test, build beta e release
```

Note tecniche e decisioni di progetto in [`PROJECT_STATUS.md`](PROJECT_STATUS.md).

## 🗺️ Roadmap

- [x] Connessione cifrata (PAKE + ChaCha20-Poly1305)
- [x] Video H.264 adattivo
- [x] Appunti condivisi e trasferimento file
- [x] App Android
- [x] Connessione via Internet senza porte aperte né server del progetto
- [ ] Trasferimenti di file che non rallentano il video
- [ ] Cattura e input nativi su KDE / Sway Wayland (`xdg-desktop-portal`)
- [ ] Versione macOS (prima il solo viewer)
- [ ] Controllare il telefono Android da un PC

## 🤝 Contribuire

Segnalazioni e proposte sono benvenute nelle [Issues](https://github.com/4cyber/NovaDesk/issues). Per le vulnerabilità usa invece la segnalazione privata descritta in [SECURITY.md](SECURITY.md).

## 🤖 Come è sviluppato

NovaDesk è un progetto personale: l'idea, l'architettura e le scelte tecniche (video H.264, connessione P2P con iroh, cifratura, app Android) sono mie. Per scrivere il codice lavoro insieme a [Claude Code](https://claude.com/claude-code), l'assistente di programmazione di Anthropic, e per questo Claude compare tra i co-autori dei commit. Ogni funzione nasce da un problema che incontro usando l'app, la provo su PC e telefoni reali e la correggo finché non funziona come voglio, prima che finisca in una Release.

## 📄 Licenza

NovaDesk è software libero: puoi usarlo, studiarlo, modificarlo e ridistribuirlo secondo i termini della [GNU General Public License](LICENSE), versione 3 o (a tua scelta) qualsiasi versione successiva. Chi distribuisce una versione modificata deve rilasciarne anche il codice sorgente con la stessa licenza.

Il video usa [OpenH264](https://www.openh264.org/) di Cisco, scaricato dal sito di Cisco al primo uso, non incluso nell'app: *OpenH264 Video Codec provided by Cisco Systems, Inc.*
