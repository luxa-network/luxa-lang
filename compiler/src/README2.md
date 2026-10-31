# LX diagnostics (luxac) — sottolineature degli errori in VS Code

Mostra gli errori di `luxac` (sintassi, nomi, tipi) come sottolineature rosse e nel pannello **Problemi**,
mentre scrivi: il testo viene passato a `luxac - --diagnostics` dallo stdin, quindi funziona anche sulle
modifiche non salvate.

## Integrazione nella tua estensione `luxa-lang`
1. Copia `src/luxac.ts` e `src/diagnostics.ts` accanto al tuo `extension.ts`.
2. In `activate(context)` aggiungi: `registerLxDiagnostics(context);`
3. Nel tuo `package.json` copia le tre voci `lx.luxacPath`, `lx.diagnostics.enable`, `lx.diagnostics.delay`
   da `contributes.configuration`.
4. Nel tuo `activationEvents` assicurati di attivarti su `onLanguage:lx`.

I file si riconoscono per `languageId === "lx"` **oppure** estensione `.lx`, quindi funziona anche se rinomini l'id del linguaggio.

## Come funziona
- `luxac - --diagnostics` stampa un array JSON con TUTTI i problemi: `{severity, message, line, column}`.
  `line`/`column` sono 1-based, e la colonna e' in **byte UTF-8**: `spanFor` la converte nelle unita' UTF-16 di VS Code
  (necessario con testo arabo/accentato prima del punto dell'errore).
- Una sola esecuzione per documento: se scrivi mentre `luxac` gira, quella vecchia viene annullata e la sua risposta scartata.
- Se `luxac` non e' nel PATH compare un solo avviso con il pulsante per aprire `lx.luxacPath`.

## Sviluppo
```
npm install
LUXAC=/percorso/di/luxac npm test      # compila e lancia 17 test (usano il vero binario luxac)
```
