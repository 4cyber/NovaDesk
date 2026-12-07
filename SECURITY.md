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

### 1. Richieste senza password: nessuna prova di chi c'è dall'altra parte

Quando ci si collega **senza password** (richiesta da accettare sul PC remoto), la connessione è cifrata ma nessuno dei due lati dimostra chi è. I due schermi mostrano un codice di 6 cifre: se coincidono, nessuno si è messo in mezzo.

Dalla 1.0.14 il codice nasce con un impegno preso in anticipo (*commit and reveal*, come in Bluetooth e ZRTP): il viewer fissa il suo contributo prima di vedere quello dell'host e lo rivela solo dopo. Chi si mette in mezzo deve scegliere le sue chiavi senza sapere quale codice ne uscirà: ha una possibilità su un milione per tentativo, e ogni tentativo è una richiesta che qualcuno deve accettare. Prima il codice aveva 4 cifre e dipendeva solo dalle chiavi, che chi stava in mezzo poteva provare finché i codici coincidevano.

- **Cosa fare:** confronta davvero il codice sui due schermi prima di accettare. Per i PC tuoi usa comunque una password (temporanea o fissa), che dimostra anche chi è l'host.
- **Attenuato anche così:** in questa modalità il viewer non invia al PC remoto gli appunti presenti prima della connessione e non scarica da solo i file copiati laggiù.
- **Versioni precedenti:** le richieste senza password tra una 1.0.14 e una versione più vecchia vengono rifiutate; con la password ci si collega come prima.

### 2. `settings.json` permette di collegarsi senza conoscere la password fissa

La password fissa è salvata come hash Argon2, ma quell'hash è esattamente il segreto usato per collegarsi. Chi lo ottiene può collegarsi come se conoscesse la password, senza doverla indovinare. Nello stesso file c'è la chiave privata dell'ID Internet del PC.

Il file si trova in `~/.config/novadesk/` su Linux e in `%APPDATA%\novadesk\` su Windows.

- **Già protetto:**
  - chi è collegato da remoto (anche in "solo file") non può leggere, scrivere né elencare la cartella di configurazione di NovaDesk;
  - su **Windows** i due segreti sono cifrati con **DPAPI** per l'utente: una copia del file (un backup, il disco letto da un altro sistema, un altro utente del PC) non basta. Se Windows non riesce più ad aprirli (per esempio dopo che un amministratore ha reimposto la password dell'account), NovaDesk li conserva così come sono e lo segnala nelle Impostazioni: la password fissa va reimpostata e l'ID Internet è provvisorio finché non si riaprono;
  - su **Linux** il file è leggibile solo dal suo proprietario (permessi 0600).
- **Resta esposto a:** programmi in esecuzione con il tuo account, che su Windows possono chiedere loro stessi a DPAPI di aprire i valori. Su Linux anche a backup non cifrati della cartella utente.
- **Cosa fare:** se pensi che il file sia stato copiato, cambia la password fissa (cambia anche l'hash). La chiave Internet invece si rigenera solo cancellando `settings.json`: l'ID Internet cambia, e va ridato a chi si collega.
- **Correzione prevista:** un PAKE "aumentato" (OPAQUE), con cui sul disco resta solo un verificatore che non basta per collegarsi.

### 3. Servizio di sistema su Windows: la UAC non protegge da un malware dell'utente

Il servizio è **facoltativo** e spento di default. Lo può attivare solo un amministratore, e serve una password fissa di almeno 12 caratteri. Una volta attivo, l'agente che gira come SYSTEM esegue l'input inviato dall'app NovaDesk dell'utente anche sul prompt UAC, sulla schermata di blocco e nelle finestre da amministratore.

- **Già protetto:**
  - l'agente risponde solo al `novadesk.exe` installato in *Programmi*, nella stessa sessione;
  - mentre il servizio è attivo, NovaDesk rifiuta le connessioni in rete locale che partono dallo stesso PC (loopback e qualsiasi indirizzo delle sue schede di rete). Così un programma che ha letto l'hash della password fissa non può collegarsi al NovaDesk locale per cliccare "Sì" sulla UAC. Effetto collaterale: chi raggiunge l'host con un tunnel che termina sul PC stesso (ssh -L, cloudflared, portproxy) viene rifiutato mentre il servizio è attivo.
- **Resta esposto a:** un programma malevolo che gira già con l'account dell'utente e si inserisce nel processo di NovaDesk, oppure che si collega al PC passando da Internet (da lì non si distingue se la connessione parte dal PC stesso), oppure che porta l'hash su un altro PC. Su un account amministratore può aggirare la UAC. Su un account standard non basta, perché il prompt chiede la password di un amministratore. Il servizio non permette di eseguire codice come SYSTEM. Altri programmi di controllo remoto con un servizio simile hanno lo stesso limite.
- **Cosa fare:** attiva il servizio solo se ti serve controllare la schermata di blocco e la UAC da remoto.

### 4. La modalità "solo file" non è un recinto

Una sessione **solo trasferimento file** non mostra lo schermo e non controlla mouse e tastiera, ma può leggere **tutti i file dell'utente del PC remoto** (tranne le cartelle di NovaDesk: impostazioni, codec scaricato, dati dell'app con le password salvate) e, di default, anche scriverli. Chi può scrivere file in cartelle come quella dei programmi in avvio automatico può far eseguire codice al prossimo accesso.

- **Cosa fare:** concedi "solo file" solo a chi daresti anche il controllo completo, oppure accendi *Impostazioni → Sessioni solo file: solo scaricare*: chi si collega per i soli file potrà prendere file ma non mandarne né creare cartelle.

### 5. Client web nel browser: pagina in HTTP

Il client web è **spento di default** dalla 1.0.14 e si accende in *Impostazioni → Client web nel browser*. Da acceso, la pagina `http://IP:7860` arriva in HTTP semplice. Chi intercetta passivamente non vede niente, perché il contenuto è cifrato come nell'app, ma chi controlla attivamente la rete potrebbe modificare la pagina prima che arrivi al browser e leggere la password scritta lì. Su HTTP il browser non salva la password fissa, che va riscritta a ogni accesso.

- **Cosa fare:** accendilo solo su reti di cui ti fidi; altrimenti usa l'app desktop o Android.

### 6. L'ID a 9 cifre è comodo, non sicuro

Chiunque conosca le 9 cifre può far puntare l'ID al proprio PC. L'app se ne accorge e lo segnala nelle Impostazioni, e un PC già salvato in rubrica viene riconosciuto dalla sua chiave e non dall'ID. Per un PC nuovo, invece, l'ID breve non garantisce di arrivare al PC giusto.

- **Cosa fare:** per i PC da raggiungere spesso via Internet, salvali in rubrica o usa l'**ID Internet** lungo (64 caratteri), che non si può falsificare.

### 7. I limiti ai tentativi si possono usare per bloccare gli accessi

Per fermare chi prova password a raffica, oltre 30 tentativi falliti in un minuto (o 30 richieste senza password ancora in attesa) bloccano per un minuto tutti i nuovi accessi da quella via: rete locale oppure Internet, separatamente. Chi conosce l'ID a 9 cifre, o sta nella tua rete, può quindi impedire per un po' a tutti di collegarsi da quella via, e far comparire richieste di accesso una alla volta. Non ottiene l'accesso.

- **Cosa fare:** se succede, spegni per un po' le richieste senza password o l'accesso via Internet nelle Impostazioni.

### 8. Il testo copiato sul PC remoto arriva negli appunti

Gli appunti sono condivisi nei due sensi: il testo che si copia sul PC remoto finisce negli appunti di chi si collega, anche in una richiesta senza password (dove nessuno ha dimostrato chi è l'host). Un host malevolo potrebbe mettere lì un comando sperando che venga incollato in un terminale.

- **Cosa fare:** prima di incollare in un terminale qualcosa che viene da un PC remoto, guardalo.

### 9. Il QR code contiene la password temporanea

Il QR nella colonna a sinistra serve all'app Android per collegarsi senza scrivere nulla, quindi contiene la password temporanea, la stessa scritta lì accanto. Una foto, uno screenshot o una condivisione dello schermo la rendono leggibile anche a una macchina.

- **Cosa fare:** se lo schermo è stato visto da altri, genera una nuova password temporanea con il pulsante accanto.

### 10. Cosa vedono i relay

Se la connessione passa da un relay (di default quelli pubblici di n0), il relay non vede né lo schermo né la password. Vede però gli indirizzi IP dei due PC, quando sono collegati e quanto traffico passa. Lo stesso vale per il server degli ID di n0 (`dns.iroh.link`), che sa quale ID a 9 cifre punta a quale ID Internet.

- **Cosa fare:** se non vuoi passare da n0, imposta un relay personale nelle Impostazioni, su entrambi i PC.

### 11. Linux: accesso a `/dev/uinput`

Per l'input su KDE, Sway e X11, il pacchetto `.deb` installa una regola udev che dà accesso a `/dev/uinput` all'**utente della sessione attiva** (`uaccess`). I programmi di quell'utente possono quindi creare una tastiera virtuale. È lo stesso utente che già controlla la sessione, ma su un PC condiviso va tenuto presente. Su GNOME Wayland la regola non viene usata.
