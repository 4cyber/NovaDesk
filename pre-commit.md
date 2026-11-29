# Da committare

Lavoro fatto ma non ancora committato. Ogni push su `main` compila e pubblica una Release, quindi le correzioni si raccolgono qui (anche per più giorni) e si committano tutte insieme. Dopo il push questa lista si svuota: il riassunto finisce nel messaggio di commit e in `PROJECT_STATUS.md`.

Per ogni voce: cosa cambia, file toccati, come è stato verificato e cosa resta da provare.

- **Dialogo richiesta di accesso** (`client/src/components/AccessRequestDialog.tsx`): `autoFocus` spostato su "Rifiuta" e pulsante "Accetta" disattivato per 2 s dall'apertura con conto alla rovescia visibile (`Accetta (2 s)` → `Accetta`); da provare a mano l'arrivo di una richiesta mentre si digita.
