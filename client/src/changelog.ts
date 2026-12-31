/** What changed in each version, for people using the app (Settings → Novità).
 *  Newest first. The version number of a release is chosen by the CI (first free
 *  1.0.x tag), so the entry on top is the one being prepared. */
export interface ChangelogEntry {
  version: string;
  /** Release day, `YYYY-MM-DD`. */
  date: string;
  items: string[];
}

export const CHANGELOG: ChangelogEntry[] = [
  {
    version: '1.0.16',
    date: '2026-12-31',
    items: [
      'Android: durante la sessione lo schermo del telefono resta acceso e l\'immagine occupa tutto il display. Le barre di sistema tornano per un attimo strisciando dal bordo.',
      'Telefono nella stessa rete del PC, qualità "Auto": il PC manda l\'immagine alla misura del display invece che sempre intera. Meno dati e meno lavoro per il telefono, soprattutto con schermi 2K e 4K.',
      'Telefono: tieni premuto e trascina per spostare finestre e selezionare testo. Tenere premuto e lasciare resta il click destro.',
      'Telefono, modalità trackpad: il puntatore segue anche i movimenti lenti del dito, che prima andavano persi.',
      'Telefono: la barra della sessione è più compatta, si nasconde da sola dopo un tocco e quando lavori sullo schermo remoto. Pulsanti più grandi in tutta l\'app.',
      'Android: il tasto Indietro chiude menu, file e finestre aperte. Nella sessione va premuto due volte per disconnettersi.',
      'Android: nella schermata principale i PC salvati vengono prima del modulo di connessione.',
      'Android: tolto il pulsante "Scarica" nel trasferimento file. Diceva "completato" ma sul telefono non salvava niente. Inviare file dal telefono funziona come prima.',
      'Se l\'immagine si rovina o diventa nera (telefono tornato in primo piano, driver video riavviato) NovaDesk ne chiede subito una nuova.',
      'Se sul PC remoto cambia la risoluzione, o si collega o scollega un monitor, la sessione si adegua da sola e il mouse resta preciso. Serve il PC remoto aggiornato.',
      'Tasti e pulsanti del mouse non restano più premuti sul PC remoto quando la sessione cade o la finestra perde il focus durante un trascinamento.',
      'Impostazioni più robuste: se il file si rovina, NovaDesk riparte dalla copia precedente.',
      'Trasferimento file: errori di scrittura e disco pieno vengono segnalati invece di risultare "completato", e le cartelle molto grandi si inviano senza bloccarsi.',
      'Vari rafforzamenti di sicurezza nell\'accesso, nella rubrica e nel trasferimento file. Consigliato aggiornare tutti i PC.',
    ],
  },
  {
    version: '1.0.15',
    date: '2026-12-09',
    items: [
      'Nella schermata principale ogni dispositivo mostra in grande il suo ID NovaDesk, con il nome e l\'indirizzo sotto. I PC salvati prima che NovaDesk conoscesse il loro ID restano col nome.',
      'L\'editore dell\'app è "Andrea Belli - 4cyber": lo vedi in Windows tra le app installate e nelle proprietà del programma (prima compariva "novadesk").',
      'Android: il pulsante "QR" non chiude più l\'app. Il lettore si apre, inquadra il codice nella colonna a sinistra di NovaDesk sul PC e si collega da solo.',
    ],
  },
  {
    version: '1.0.14',
    date: '2026-12-07',
    items: [
      'Mouse molto più fluido quando muovi le cose sul PC remoto (trascinare finestre, scorrere): i movimenti arrivano con il ritmo con cui li fai, anche su Wi-Fi e via relay, invece che a scatti. Servono entrambi i PC aggiornati.',
      'PC remoto Linux con GNOME (Wayland): viene inviato solo ciò che cambia sullo schermo, come già su Windows. Molta meno banda e meno della metà del processore usato. Non serve più installare GStreamer.',
      'PC remoto Linux su X11: cattura dello schermo molto più veloce (più del doppio dei fotogrammi al secondo) e il puntatore va finalmente dove lo metti.',
      'Il telefono e il PC che guardano lo schermo remoto lavorano meno: la decifratura dell\'immagine avviene in un thread separato, così tocco e mouse restano reattivi.',
      'Windows: l\'immagine parte appena lo schermo cambia, senza attese, e il primo fotogramma di una sessione arriva subito con la qualità scelta.',
      'Rubrica più sicura: un PC salvato si sposta al nuovo indirizzo, o si unisce a un\'altra voce, solo dopo che ha dimostrato di essere lo stesso PC con la sua chiave. Prima bastava che un dispositivo nella rete annunciasse il suo ID. Il PC remoto deve avere la 1.0.14: con le versioni precedenti la voce resta dov\'è.',
      'ID NovaDesk via Internet: se qualcuno fa puntare le tue 9 cifre a un altro PC, NovaDesk se ne accorge, le riporta al tuo e te lo segnala nelle Impostazioni. Chi si collega a un PC in rubrica usa la chiave salvata e non si fa dirottare.',
      'Spegnere l\'accesso via Internet o cambiare il relay non blocca più per qualche secondo chi si sta collegando nella rete locale.',
      'Windows: il servizio di sistema non torna più da solo dopo che lo hai disinstallato. Resta attivo negli aggiornamenti a mano dalla 1.0.14 in poi; aggiornando a mano dalla 1.0.13 va riattivato un\'ultima volta nelle Impostazioni.',
      'Android: tornando all\'app la lista "Nella tua rete" non si svuota più per un attimo.',
      'Android: anche dal telefono basta l\'ID NovaDesk a 9 cifre per collegarsi a un PC fuori dalla tua rete, via Internet come dal computer. L\'app Android non si aggiorna da sola: scarica il nuovo APK dalla pagina della versione.',
      'Android: il pulsante "QR" inquadra il codice nella colonna a sinistra di NovaDesk sul PC e si collega da solo, con la password già compilata.',
      'Telefono: un tocco veloce è un click sinistro, un tocco tenuto premuto è un click destro (con una vibrazione). Prima il tocco cliccava due volte e il mouse era quasi inutilizzabile.',
      '"Connetti" senza password scritta chiede la password del PC (temporanea o fissa). Collegarsi senza password e far accettare chi è davanti al PC è ora una scelta esplicita: "Chiedi di accettare".',
      'Dopo un clic su un pulsante della barra in alto (per esempio Oscura schermo), Invio e Spazio vanno al PC remoto invece di premere di nuovo quel pulsante.',
      'Trascinando file sullo schermo remoto si vede la percentuale di invio, con il pulsante per annullare.',
      'Chiudendo la finestra quando NovaDesk resta nella tray, anche la sessione remota si chiude: prima il PC remoto restava collegato senza che nessuno lo vedesse.',
      'Quando copi del testo sul PC remoto compare la conferma "Testo copiato dal PC remoto", e su Windows la copia riprova se gli appunti sono occupati da un altro programma.',
      'Richieste di accesso senza password più sicure: il codice da confrontare sui due schermi ha 6 cifre ed è costruito in modo che chi si mette in mezzo alla connessione non possa farlo coincidere (prima poteva provare chiavi finché i codici erano uguali). Servono entrambi i PC aggiornati alla 1.0.14: con le versioni precedenti ci si collega solo con la password.',
      'Il client web nel browser (http://indirizzo:7860) è spento di default, perché la pagina arriva senza HTTPS: si accende in Impostazioni → Rete → Client web nel browser.',
      'Windows: l\'hash della password fissa e la chiave dell\'ID Internet sono cifrati nel file delle impostazioni con la protezione di Windows (DPAPI): una copia del file non basta più per collegarsi.',
      'Windows con il servizio di sistema attivo: rifiutate le connessioni che partono dallo stesso PC, che un programma malevolo avrebbe potuto usare per cliccare la richiesta di amministratore.',
      'Nuova opzione "Sessioni solo file: solo scaricare": chi si collega per i soli file può prendere file ma non mandarne.',
      'L\'ID Internet lungo non è più nella colonna a sinistra: basta l\'ID a 9 cifre. Resta nelle Impostazioni, con link e QR, per i casi in cui serve.',
    ],
  },
  {
    version: '1.0.13',
    date: '2026-11-21',
    items: [
      'Via Internet lo schermo arriva come video H.264: molta meno banda e molta più fluidità, soprattutto quando la connessione passa da un relay (provato: circa 54 fotogrammi al secondo contro una ventina). Il codec OpenH264 di Cisco si scarica da solo al primo uso e si può spegnere nelle Impostazioni. Serve aggiornare anche il PC remoto.',
      'Via Internet basta l\'ID NovaDesk a 9 cifre con la password: niente più ID lungo da dettare al telefono. L\'ID lungo, il link e il QR continuano a funzionare.',
      'Rubrica: un PC salvato resta valido anche quando il router gli cambia indirizzo IP. Viene ritrovato in rete dal suo ID, con il nome e la password salvata. In rubrica si può aggiungere un PC anche scrivendo il suo ID.',
      'Android: i PC con NovaDesk nella stessa rete Wi-Fi compaiono da soli in "Nella tua rete".',
      'Windows: aggiornando a mano con l\'installer, il servizio di sistema resta attivo invece di dover essere riattivato.',
      'Via relay il ritardo fisso della linea non viene più scambiato per un intasamento: immagine più fluida anche quando si usano le immagini JPEG.',
    ],
  },
  {
    version: '1.0.12',
    date: '2026-11-11',
    items: [
      'Qualità "Auto", ora predefinita: immagine piena quando il collegamento regge; se è lento si alleggerisce solo ciò che si muove molto (video, scorrimento) e torna nitido appena lo schermo si ferma. Scrivere e leggere restano sempre nitidi.',
      '"Alta" resta davvero alta anche via Internet: prima su un collegamento lento l\'immagine veniva rimpicciolita fino a meno di metà, qualunque profilo fosse scelto. Servono entrambi i PC aggiornati.',
      'A schermo fermo non viene più rimandata l\'immagine intera ogni 3 secondi: meno banda sprecata sui relay.',
      'Un PC salvato che non risponde al suo indirizzo passa da solo al suo ID Internet anche quando la connessione locale fallisce dopo il primo controllo; un indirizzo che non risponde viene abbandonato dopo 5 secondi invece di restare in attesa.',
      'Se una schermata va in errore compare un messaggio con il motivo e il pulsante per tornare indietro, invece di una pagina bianca. Sul telefono la tastiera viene chiusa prima di aprire lo schermo remoto.',
    ],
  },
  {
    version: '1.0.11',
    date: '2026-11-10',
    items: [
      'Viene inviato solo ciò che cambia sullo schermo: scrivendo o muovendo il mouse passa una piccola parte dell\'immagine invece di tutta. Molta meno banda e più fluidità, soprattutto via Internet. Servono entrambi i PC aggiornati; non ancora attivo quando il PC remoto è Linux con GNOME su Wayland.',
    ],
  },
  {
    version: '1.0.10',
    date: '2026-11-10',
    items: [
      'Tasti che restavano premuti sul PC remoto (numeri che non scrivevano, lettere che aprivano scorciatoie di Windows): ora vengono rilasciati quando la finestra perde il fuoco o la sessione si chiude.',
      'Via Internet su collegamenti lenti: il PC remoto manda meno fotogrammi alla volta e alleggerisce da solo l\'immagine, invece di accumulare ritardo fino a far cadere la connessione. Serve aggiornare anche il PC remoto.',
      'Un PC salvato si collega dalla rete locale ogni volta che risponde, e passa da Internet solo se non risponde (prima bastava che non venisse rilevato).',
      'Android: i PC salvati che hanno anche un ID Internet si collegano di nuovo.',
      'Relay personale: spiegato com\'è fatto un indirizzo valido, rifiutati quelli con sottocartella, avviso se il relay non risponde.',
      'Un avviso dice quando l\'ID Internet di un PC viene salvato.',
    ],
  },
  {
    version: '1.0.9',
    date: '2026-10-29',
    items: [
      'Tastiera su PC remoti Windows: con Maiusc o Bloc Maiusc ora scrive (prima non usciva nulla), e AltGr funziona (@, #, €).',
      'Mouse nel punto giusto sui PC Windows con lo schermo ingrandito (120-150%) quando è attivo il servizio di sistema.',
      'Un solo puntatore: con mouse o trackpad quello del PC remoto non insegue più il tuo. Ricompare quando lo muove chi è lì; dalla barra si può tenere sempre visibile.',
      'Via Internet la barra mostra se il collegamento è diretto o passa da un relay, con la latenza. Sui relay, che hanno poca banda, la qualità scende da sola a "Veloce" per restare fluida.',
    ],
  },
  {
    version: '1.0.8',
    date: '2026-10-29',
    items: [
      'Accesso via Internet (facoltativo, spento di default): collegamento diretto tra i due PC con l\'ID Internet, da copiare, come link o QR code. Nessun server di NovaDesk in mezzo.',
      'I PC salvati ricordano il loro ID Internet: "Connetti" usa la rete di casa se il PC c\'è, altrimenti passa da Internet.',
      'Richiesta di accesso senza password: chi è al PC accetta o rifiuta, con un codice di 4 cifre da confrontare sui due schermi. Facoltativo: conferma per ogni connessione.',
      'Solo trasferimento file: pulsante "File" accanto a "Connetti". Niente schermo, mouse e tastiera, solo i file (e molta meno banda).',
      'Novità di ogni versione nelle impostazioni.',
      'Nuova icona dell\'app.',
      'Android: la schermata non finisce più sotto le barre del telefono, la tastiera non copre la pagina e la linguetta per riaprire la barra del viewer si tocca facilmente.',
      'Sicurezza: siti aperti nel browser non possono più chiedere l\'accesso al PC, regole più strette su cosa l\'app può caricare, cartella degli appunti privata su Linux.',
      'Trasferimento file: un elemento sparito dal PC remoto ora dà un errore invece di un "completato" vuoto.',
    ],
  },
  {
    version: '1.0.7',
    date: '2026-10-28',
    items: [
      'Servizio di sistema per Windows: controllo anche delle richieste di amministratore (UAC) e della schermata di blocco, Ctrl+Alt+Canc dal viewer.',
      'Registro accessi: chi si è collegato, quando, con quale password, i tentativi falliti. La sessione in corso si chiude con "Disconnetti".',
      'Scelta del monitor sui PC con più schermi e modalità privacy (schermo nero per chi è al PC, su Windows).',
      'Più fotogrammi al secondo tra due PC veri; file ricevuti controllati con SHA-256.',
      'Limiti più severi ai tentativi di accesso.',
    ],
  },
  {
    version: '1.0.6',
    date: '2026-10-27',
    items: [
      'Rubrica: PC salvati con un nome, stella, rinomina e aggiunta a mano.',
      'Menu delle scorciatoie (Win+D, Alt+Tab, Ctrl+Maiusc+Esc…) nella barra del viewer.',
      'Blocco di mouse e tastiera del PC remoto (Windows), sbloccabile con Ctrl+Alt+Canc.',
      'Lo stream riparte da solo dopo una richiesta UAC o la schermata di blocco, con un avviso nel viewer.',
      'Se il PC remoto non risponde più il viewer chiude la connessione invece di restare fermo.',
    ],
  },
  {
    version: '1.0.5',
    date: '2026-10-26',
    items: [
      'Trasferimento file: schermata dedicata con i due PC affiancati, invio e ricezione di file e cartelle.',
      'File trascinati sulla finestra del viewer e copia-incolla di file tra i due PC.',
    ],
  },
  {
    version: '1.0.4',
    date: '2026-10-26',
    items: [
      'Host Windows a circa 55 fotogrammi al secondo.',
      'Appunti condivisi (testo) tra i due PC; clic destro inviato solo al PC remoto.',
      'Password fissa ricordata in modo sicuro nei recenti.',
      'Tastiera del telefono più affidabile; client web rifatto.',
    ],
  },
  {
    version: '1.0.3',
    date: '2026-10-21',
    items: ['App Android per controllare un PC dal telefono.'],
  },
  {
    version: '1.0.2',
    date: '2026-10-21',
    items: ['I PC con NovaDesk nella stessa rete compaiono da soli in "Nella tua rete".'],
  },
  {
    version: '1.0.1',
    date: '2026-10-21',
    items: ['Connessione cifrata: la password non viaggia più in rete.'],
  },
  {
    version: '1.0.0',
    date: '2026-10-21',
    items: [
      'Prima versione: controllo remoto in rete locale fino a 60 fotogrammi al secondo, nuova interfaccia, aggiornamenti automatici.',
    ],
  },
];

/** Compares `1.0.10` and `1.0.9` as numbers. */
export function compareVersions(a: string, b: string): number {
  const pa = a.split('.').map(n => parseInt(n, 10) || 0);
  const pb = b.split('.').map(n => parseInt(n, 10) || 0);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const d = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (d) return d;
  }
  return 0;
}
