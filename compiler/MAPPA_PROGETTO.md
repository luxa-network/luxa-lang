# Mappa del progetto LUXA Compiler

## Panoramica

`luxac` è un compilatore scritto in Rust per il linguaggio di smart contract LX (`.lx`). Legge il sorgente, costruisce un albero sintattico (AST) e genera rappresentazioni per due piattaforme:

- **CosmWasm**, in Rust;
- **EVM**, in Solidity `^0.8.20`.

Il progetto espone sia una libreria Rust sia un programma da riga di comando.

## Struttura

```text
luxac/
├── Cargo.toml                 # Configurazione del package, della libreria e del binario
├── Cargo.lock                 # Versioni risolte delle dipendenze Rust
├── MAPPA_PROGETTO.md          # Questa guida
├── examples/
│   ├── vault.lx               # Esempio di staking armonico
│   └── vault.luxa             # Variante dello stesso esempio
└── src/
    ├── main.rs                # CLI: legge un file LX e mostra il risultato
    ├── lib.rs                 # API pubblica e pipeline di compilazione
    ├── lexer.rs               # Sorgente LX → token
    ├── parser.rs              # Token → AST; diagnostica gli errori con numero di riga
    ├── ast.rs                 # Tipi che descrivono programmi, contratti, istruzioni ed espressioni
    ├── stdlib.rs              # Funzioni standard e helper generati
    ├── codegen_cosmwasm.rs    # AST → sorgente di contratto CosmWasm
    └── codegen_solidity.rs    # AST → sorgente di contratto Solidity
```

## Flusso di compilazione

```text
file .lx
   │
   ▼
lexer.rs ── token con posizione di riga
   │
   ▼
parser.rs ── parsing ricorsivo e costruzione dell'AST (ast.rs)
   │
   ├── codegen_cosmwasm.rs ── codice Rust/CosmWasm
   ├── codegen_solidity.rs ── codice Solidity
   └── serde_json ────────── rappresentazione testuale dell'AST
```

La funzione pubblica `compile_luxa` in `src/lib.rs` coordina la pipeline e restituisce un `CompilationResult` con il nome del contratto, entrambi i sorgenti generati e l'AST. In caso di errore di parsing restituisce messaggio e riga tramite `CompilationError`.

## Componenti principali

- **CLI (`src/main.rs`)**: accetta il percorso di un file sorgente. Per impostazione predefinita stampa il sorgente CosmWasm; con `--json` restituisce in JSON tutti i campi del risultato.
- **Lexer (`src/lexer.rs`)**: riconosce identificatori, numeri, stringhe, simboli e commenti su riga o blocco. Il riconoscimento delle parole chiave è demandato al parser.
- **Parser e AST (`src/parser.rs`, `src/ast.rs`)**: modellano import, stato, costanti, eventi, inizializzatore, azioni, query, istruzioni ed espressioni.
- **Libreria standard (`src/stdlib.rs`)**: include helper matematici (`sqrt`, `pow`, `min`, `max`, `abs`) e per stringhe (`concat`, `len`); individua le funzioni effettivamente usate dal programma.
- **Generatori (`src/codegen_cosmwasm.rs`, `src/codegen_solidity.rs`)**: traducono tipi e costrutti LX nei rispettivi scheletri di contratto e nei punti di ingresso specifici delle piattaforme.

## Esempio incluso

`examples/vault.lx` descrive il contratto `LuxaHarmonicStaking`: memorizza il proprietario, i depositi e l'altezza di staking; espone le azioni `stake`, `claim_reward` e `submit_checkpoint`, oltre alla query `get_staked_balance`. `examples/vault.luxa` contiene una variante del medesimo esempio.

Le due varianti non sono identiche: nella versione `.lx` la ricompensa è limitata al totale attualmente depositato (`min(final_reward, total_staked)`), mentre nella `.luxa` viene emessa la ricompensa calcolata senza quel limite. Verificare quale versione usare se il comportamento economico dell'esempio è rilevante.

## Avvio rapido

Dalla cartella del progetto:

```powershell
cargo run -- examples/vault.lx
cargo run -- examples/vault.lx --json
```

Per compilare il progetto:

```powershell
cargo build
```

## Dipendenze e stato

Il progetto usa Rust 2021 e ha due dipendenze dirette: `serde` (con derive) e `serde_json`. Nel repository non risultano directory di test dedicate né documentazione preesistente; perciò questa mappa descrive la struttura e il comportamento ricavati dal codice, non un processo di test o rilascio.

**Nota sui primitivi neural:** nei generatori attuali la verifica neural generata è un placeholder: la versione CosmWasm restituisce sempre `true` e quella Solidity un punteggio fisso. Non va considerata una verifica crittografica effettiva.
