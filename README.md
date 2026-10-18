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
- ⚡ **Streaming fino a 60 fps**: su GNOME Wayland usa la cattura nativa di Mutter tramite PipeWire, con cursore incorporato e frame inviati solo quando lo schermo cambia.
- 🌐 **Accesso dal browser**: da qualsiasi telefono, tablet o PC basta aprire `http://<IP_DEL_PC>:7860`, senza installare nulla.
- 🖱️ **Mouse, tastiera e touch**: trackpad virtuale o touch diretto, scroll a due dita, tasti speciali (`Win`, `Ctrl+Alt+Canc`).
- 🎚️ **Profili di qualità**: *Alta / Bilanciata / Veloce*, modificabili durante la sessione.
- 🖥️ **Modalità server**: `novadesk --server` avvia solo l'host, senza finestra (ideale come servizio).
- 🪶 **Leggero**: pacchetto da ~3,5 MB, nessun runtime da installare (niente Python, niente Electron).

## 📥 Download

Scarica l'ultima versione dalla pagina **[Releases](https://github.com/4cyber/NovaDesk/releases/latest)**:

| Sistema | File |
| :--- | :--- |
| Ubuntu, Debian, Linux Mint, Pop!_OS, Zorin | `NovaDesk_x.y.z_amd64.deb` |
| Fedora, openSUSE, RHEL | `NovaDesk-x.y.z-1.x86_64.rpm` |
| Qualsiasi distro Linux | `NovaDesk_x.y.z_amd64.AppImage` |
| Windows 10 / 11 | `NovaDesk_x.y.z_x64-setup.exe` oppure `.msi` |

---

## 🐧 Installazione su Linux

> Requisiti: x86_64 con glibc ≥ 2.35 (Ubuntu 22.04+, Debian 12+, Fedora 36+, Mint 21+).

### Ubuntu / Debian / Mint (`.deb`)

```bash
sudo apt install ./NovaDesk_*_amd64.deb
```

Il pacchetto installa da solo tutte le dipendenze (WebKitGTK, GStreamer, plugin PipeWire) e la regola udev per l'input.

### Fedora / openSUSE (`.rpm`)

```bash
sudo dnf install ./NovaDesk-*.x86_64.rpm
```

### AppImage (qualsiasi distro)

L'AppImage contiene l'interfaccia ma **non** GStreamer, che serve per lo streaming nativo su GNOME Wayland. Installalo dal gestore pacchetti:

```bash
# Ubuntu / Debian / Mint
sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-good

# Fedora
sudo dnf install gstreamer1 gstreamer1-plugins-good pipewire-gstreamer

# Arch / Manjaro / EndeavourOS
sudo pacman -S gstreamer gst-plugins-good gst-plugin-pipewire

# Poi avvia l'AppImage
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

### Compatibilità dello streaming

| Ambiente | Cattura schermo | Input |
| :--- | :--- | :--- |
| GNOME Wayland | ✅ Nativa Mutter + PipeWire (veloce) | ✅ Mutter RemoteDesktop |
| X11 (qualsiasi DE) | 🟡 xcap (più lenta) | ✅ uinput / XTest |
| KDE / Sway Wayland | 🟡 xcap tramite portale (lenta) | ✅ uinput |
| Windows 10 / 11 | 🟡 xcap / DXGI | ✅ SendInput |

## 🪟 Installazione su Windows

Esegui l'installer `.exe` (o il `.msi`). Note:
- L'eseguibile non è firmato: SmartScreen mostra un avviso, clicca su *Ulteriori informazioni → Esegui comunque*.
- Al primo avvio Windows chiede di consentire la porta 7860 nel firewall: accetta per le reti private.
- `Ctrl+Alt+Canc` inviato da remoto viene ignorato da Windows (è una sequenza protetta) e, senza privilegi di amministratore, non si possono controllare le finestre elevate (UAC).

---

## 🎮 Utilizzo

1. **Sul PC da controllare** avvia NovaDesk: la scheda *Questo Host* mostra IP, ID e password di sessione.
2. **Dall'altro dispositivo**:
   - con l'app NovaDesk: scheda *Controllo Remoto*, inserisci IP e password;
   - dal browser: apri `http://<IP_DEL_PC>:7860` e inserisci la password.
3. Durante la sessione, l'HUD in alto mostra gli FPS e permette di cambiare qualità, modalità touch, schermo intero e tasti speciali.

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

NovaDesk oggi comunica in **HTTP/WebSocket non cifrato** sulla rete locale. **Non esporre la porta 7860 direttamente su Internet.** Per collegarti da fuori casa:

1. **[Tailscale](https://tailscale.com/)** (consigliato): VPN mesh gratuita e cifrata, poi usa l'IP Tailscale del PC.
2. **Cloudflare Tunnel**: `cloudflared tunnel --url http://localhost:7860` fornisce un indirizzo HTTPS.
3. **WireGuard** / VPN del router.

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
  libwayland-dev libxcb1-dev libxcb-randr0-dev libxrandr-dev libudev-dev \
  gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-good

# Fedora
sudo dnf group install c-development
sudo dnf install curl wget file openssl-devel webkit2gtk4.1-devel libappindicator-gtk3-devel \
  librsvg2-devel libxdo-devel pipewire-devel clang-devel dbus-devel mesa-libgbm-devel \
  mesa-libEGL-devel wayland-devel libxcb-devel libXrandr-devel systemd-devel \
  gstreamer1 gstreamer1-plugins-good pipewire-gstreamer

# Arch / Manjaro
sudo pacman -S --needed base-devel curl wget file openssl webkit2gtk-4.1 libappindicator-gtk3 \
  librsvg xdotool pipewire clang dbus mesa wayland libxcb libxrandr \
  gstreamer gst-plugins-good gst-plugin-pipewire
```

Su **Windows** servono [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (carico di lavoro *Sviluppo di applicazioni desktop con C++*) e WebView2 (già presente in Windows 10/11).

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
- `NOVADESK_GST_DEBUG=1`: mostra gli errori di GStreamer della pipeline di cattura.

---

## 📦 Release automatiche

Ogni push su `main` avvia la GitHub Action [`release.yml`](.github/workflows/release.yml), che compila Linux (Ubuntu 22.04) e Windows e pubblica una nuova Release con tutti i pacchetti.

- La versione è `MAJOR.MINOR` da `client/src-tauri/tauri.conf.json` più il numero di commit su `main` (il primo commit è `v1.0.0`, poi `v1.0.1`, ...).
  Per passare alla serie `1.1.x` cambia `"version"` in `1.1.0`.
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
│       ├── screencast.rs      Cattura nativa GNOME Wayland (Mutter + PipeWire + GStreamer)
│       └── input.rs           Iniezione input (Mutter RemoteDesktop, uinput, enigo)
├── static/index.html          Client web per browser/smartphone (servito dall'host)
├── .github/workflows/         Build e release automatiche
└── PROJECT_STATUS.md          Stato del progetto, decisioni e roadmap
```

I file `*.py` nella radice sono il vecchio prototipo Python, non più usato dall'app.

## 🗺️ Roadmap

- [ ] App Android (Tauri mobile)
- [ ] Connessione via Internet senza VPN (rendezvous / WebRTC)
- [ ] Connessione cifrata (TLS)
- [ ] Appunti e trasferimento file
- [ ] Encoder video (H.264) al posto del MJPEG

Dettagli e note tecniche in [`PROJECT_STATUS.md`](PROJECT_STATUS.md).
