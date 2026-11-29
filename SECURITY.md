# Sicurezza di NovaDesk

## Segnalare una vulnerabilità

Non aprire una issue pubblica: usa **[Report a vulnerability](https://github.com/4cyber/NovaDesk/security/advisories/new)** (scheda *Security* del repository). La segnalazione resta privata finché non esce una correzione.

Utili: versione di NovaDesk, sistema operativo, passi per riprodurla e cosa può ottenere chi la sfrutta. NovaDesk è un progetto personale, senza team di sicurezza dedicato: le segnalazioni vengono lette e corrette appena possibile, senza tempi garantiti.

Vengono corrette solo nell'**ultima versione pubblicata**.

## Cosa protegge NovaDesk

In breve (i dettagli sono nella sezione *Sicurezza* del [README](README.md#-sicurezza)):

- **La password non viaggia in rete.** L'accesso usa un PAKE (CPace su ristretto255): chi intercetta il traffico non può provare password offline, e con una password un falso host in mezzo viene scoperto.
- **Tutto il traffico è cifrato e autenticato** (ChaCha20-Poly1305, chiavi nuove a ogni sessione), anche quando passa da un relay.
- **I tentativi sono limitati**: per indirizzo e in totale, separatamente per la rete locale e per Internet.
- **Le richieste di accesso senza password** vanno accettate da chi sta davanti al PC. "Accetta" resta disattivato per 2 secondi, così non si accetta per sbaglio mentre si scrive.
- **Gli aggiornamenti sono firmati**, e la libreria H.264 di Cisco viene controllata con il suo hash SHA-256 prima di caricarla.

## Limiti noti

Sono problemi conosciuti, non ancora risolti o legati al modo in cui funziona l'app. Conoscerli aiuta a usarla nel modo giusto.

### 1. Richieste senza password: il codice a 4 cifre non ferma chi si mette in mezzo

Quando ci si collega **senza password** (richiesta da accettare sul PC remoto), i due PC mostrano lo stesso codice a 4 cifre. Il codice però non dimostra niente contro un attaccante **attivo** che si mette in mezzo alla connessione: in LAN, oppure facendo puntare l'ID a 9 cifre al proprio PC. Con 10.000 combinazioni possibili può fare in modo che i due codici coincidano.

- **Cosa fare:** per i PC tuoi usa sempre una password (temporanea o fissa): con la password questo attacco non funziona. Usa le richieste senza password solo per un aiuto al volo, su reti di cui ti fidi.
- **Già attenuato:** in questa modalità il viewer non invia al PC remoto gli appunti presenti prima della connessione e non scarica da solo i file copiati laggiù.
- **Correzione prevista:** cambia il protocollo, quindi arriverà in una versione successiva.

### 2. `settings.json` permette di collegarsi senza conoscere la password fissa

La password fissa è salvata come hash Argon2, ma quell'hash è esattamente il segreto usato per collegarsi. Chi può leggere `settings.json` può quindi collegarsi come se conoscesse la password, senza doverla indovinare. Nello stesso file c'è in chiaro la chiave privata dell'ID Internet del PC.

Il file si trova in `~/.config/novadesk/` su Linux e in `%APPDATA%\novadesk\` su Windows.

- **Già protetto:** chi è collegato da remoto (anche in "solo file") non può leggere, scrivere né elencare la cartella di configurazione di NovaDesk.
- **Resta esposto a:** programmi in esecuzione con il tuo account, altri amministratori del PC, copie di backup non cifrate della cartella utente.
- **Cosa fare:** se pensi che il file sia stato copiato, cambia la password fissa (cambia anche l'hash). La chiave Internet invece si rigenera solo cancellando `settings.json`: l'ID Internet cambia, e va ridato a chi si collega.
- **Correzione prevista:** spostare il segreto nel portachiavi di sistema o in DPAPI, e usare un PAKE "aumentato", con cui sul disco resta solo un verificatore.

### 3. Servizio di sistema su Windows: la UAC non protegge da un malware dell'utente

Il servizio è **facoltativo** e spento di default. Lo può attivare solo un amministratore, e serve una password fissa di almeno 12 caratteri. Una volta attivo, l'agente che gira come SYSTEM esegue l'input inviato dall'app NovaDesk dell'utente anche sul prompt UAC, sulla schermata di blocco e nelle finestre da amministratore.

Un programma malevolo che gira già con l'account dell'utente può pilotare l'app NovaDesk (avviandone una copia o inserendosi nel suo processo) e far cliccare "Sì" sul prompt UAC. Su un account amministratore questo aggira la UAC. Su un account standard non basta, perché il prompt chiede la password di un amministratore. Il servizio non permette di eseguire codice come SYSTEM. Altri programmi di controllo remoto con un servizio simile hanno lo stesso limite.

- **Cosa fare:** attiva il servizio solo se ti serve controllare la schermata di blocco e la UAC da remoto.

### 4. La modalità "solo file" non è un recinto

Una sessione **solo trasferimento file** non mostra lo schermo e non controlla mouse e tastiera, ma può leggere e scrivere **tutti i file dell'utente del PC remoto**, tranne la cartella di configurazione di NovaDesk. Chi può scrivere file in cartelle come quella dei programmi in avvio automatico può far eseguire codice al prossimo accesso.

- **Cosa fare:** concedi "solo file" solo a chi daresti anche il controllo completo.

### 5. Client web nel browser: pagina in HTTP

La pagina `http://IP:7860` arriva in HTTP semplice. Chi intercetta passivamente non vede niente, perché il contenuto è cifrato come nell'app, ma chi controlla attivamente la rete potrebbe modificare la pagina prima che arrivi al browser. Su HTTP il browser non salva la password fissa, che va riscritta a ogni accesso.

- **Cosa fare:** su reti non fidate usa l'app desktop.

### 6. L'ID a 9 cifre è comodo, non sicuro

Chiunque conosca le 9 cifre può far puntare l'ID al proprio PC. L'app se ne accorge e lo segnala nelle Impostazioni, e un PC già salvato in rubrica viene riconosciuto dalla sua chiave e non dall'ID. Per un PC nuovo, invece, l'ID breve non garantisce di arrivare al PC giusto.

- **Cosa fare:** per i PC da raggiungere spesso via Internet, salvali in rubrica o usa l'**ID Internet** lungo (64 caratteri), che non si può falsificare.

### 7. Cosa vedono i relay

Se la connessione passa da un relay (di default quelli pubblici di n0), il relay non vede né lo schermo né la password. Vede però gli indirizzi IP dei due PC, quando sono collegati e quanto traffico passa. Lo stesso vale per il server degli ID di n0 (`dns.iroh.link`), che sa quale ID a 9 cifre punta a quale ID Internet.

- **Cosa fare:** se non vuoi passare da n0, imposta un relay personale nelle Impostazioni, su entrambi i PC.

### 8. Linux: accesso a `/dev/uinput`

Per l'input su KDE, Sway e X11, il pacchetto `.deb` installa una regola udev che dà accesso a `/dev/uinput` all'**utente della sessione attiva** (`uaccess`). I programmi di quell'utente possono quindi creare una tastiera virtuale. È lo stesso utente che già controlla la sessione, ma su un PC condiviso va tenuto presente. Su GNOME Wayland la regola non viene usata.
