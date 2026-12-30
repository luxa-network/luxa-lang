# LX diagnostics (`luxac`) — error underlines in VS Code

Displays `luxac` errors (syntax, names, types) as red underlines and in the **Problems** panel while you type: the document text is passed to `luxac - --diagnostics` via stdin, so it works on unsaved edits too.

## Integration in the `luxa-lang` extension
1. Copy `src/luxac.ts` and `src/diagnostics.ts` next to your `extension.ts`.
2. In `activate(context)`, add: `registerLxDiagnostics(context);`
3. In your `package.json`, copy the three settings: `lx.luxacPath`, `lx.diagnostics.enable`, `lx.diagnostics.delay`.
4. In your `activationEvents`, make sure you activate on `onLanguage:lx`.

Files are recognized by `languageId === "lx"` **or** the `.lx` extension, so it works even if the language id is renamed.

## How it works
- `luxac - --diagnostics` prints a JSON array containing ALL problems: `{severity, message, line, column}`.
  `line`/`column` are 1-based, and `column` is in **UTF-8 bytes**: `spanFor` converts it to VS Code UTF-16 code units
  (required when Arabic or accented text appears before the error position).
- Only one run per document at a time: if you keep typing while `luxac` is running, the previous run is canceled and its output is discarded.
- If `luxac` is not in `PATH`, a single warning notification appears with a button to open `lx.luxacPath`.

## Tests
```sh
LUXAC=/path/to/luxac npm test   # compiles and runs 17 tests against the real luxac binary
```
