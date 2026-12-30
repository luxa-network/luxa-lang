# LUXA Compiler Project Map

## Overview

`luxac` is a Rust compiler for the LX smart contract language (`.lx`). It parses the source file, builds an Abstract Syntax Tree (AST), runs name resolution and type checking, and generates code for two targets:

- **CosmWasm** (Rust);
- **EVM** (Solidity `^0.8.20`).

The project exposes both a Rust library and a command-line binary.

## Structure

```text
compiler/
├── Cargo.toml                 # Package, library, and binary configuration
├── Cargo.lock                 # Resolved Rust dependency versions
├── PROJECT_MAP.md             # This guide
├── examples/
│   ├── vault.lx               # Harmonic staking example
│   ├── vault.luxa             # Variant of the same example
│   ├── mojo.lx                # Token contract example
│   ├── pair.lx                # AMM pair example
│   ├── simple_vault.lx        # Minimal vault example
│   └── staking.lx             # Staking example
└── src/
    ├── main.rs                # CLI: reads an LX file (or stdin) and prints output
    ├── lib.rs                 # Public API, diagnostics, and compilation pipeline
    ├── lexer.rs               # LX source → tokens with line/column positions
    ├── parser.rs              # Tokens → AST with line-numbered diagnostics
    ├── ast.rs                 # Types describing programs, contracts, statements, and expressions
    ├── check.rs               # Semantic name/scope validation
    ├── typeck.rs              # Static type checker and fixed-point rules
    ├── fixed.rs               # 18-decimal fixed-point helpers
    ├── stdlib.rs              # Standard library helpers (math, strings)
    ├── codegen_cosmwasm.rs    # AST → CosmWasm Rust contract source
    └── codegen_solidity.rs    # AST → Solidity ^0.8.20 contract source
```

## Compilation Pipeline

```text
.lx file (or stdin)
   │
   ▼
lexer.rs ── tokens with line/column positions
   │
   ▼
parser.rs ── recursive-descent parsing & AST construction (ast.rs)
   │
   ▼
check.rs ── name/scope resolution
   │
   ▼
typeck.rs ── static type checking & fixed-point validation
   │
   ├── codegen_cosmwasm.rs ── Rust/CosmWasm source
   ├── codegen_solidity.rs ── Solidity ^0.8.20 source
   └── serde_json ────────── JSON AST representation
```

The public `compile_luxa` function in `src/lib.rs` orchestrates the pipeline and returns a `CompilationResult` containing the contract name, both generated targets, and the AST. On failure, it returns a `CompilationError` with message, line, and column.

## Main Components

- **CLI (`src/main.rs`)**: accepts a file path (or `-` for stdin). By default prints the generated CosmWasm source; `--json` outputs the full `CompilationResult` as JSON; `--diagnostics` outputs a JSON array of editor diagnostics.
- **Lexer (`src/lexer.rs`)**: recognizes identifiers, numbers, strings, symbols, and line/block comments while preserving multibyte UTF-8 characters.
- **Parser & AST (`src/parser.rs`, `src/ast.rs`)**: model imports, state, constants, events, typed errors, initializer, actions, queries, statements, and expressions.
- **Semantic & Type Checks (`src/check.rs`, `src/typeck.rs`)**: reject unresolved names, invalid tuple positions, reserved `_` event keys, implicit `u64`/`u256` mixing, and invalid fixed-point scaling before code generation.
- **Standard Library (`src/stdlib.rs`)**: math helpers (`sqrt`, `pow`, `min`, `max`, `abs`, `fibo`) and string helpers (`concat`, `len`), emitting only the helpers referenced by the contract.
- **Code Generators (`src/codegen_cosmwasm.rs`, `src/codegen_solidity.rs`)**: translate LX types and constructs into complete CosmWasm and Solidity contract skeletons with matching 18-decimal fixed-point math.

## Included Example

`examples/vault.lx` defines the `LuxaHarmonicStaking` contract: it stores the owner, staked balances, and staking block height, and exposes `stake`, `claim_reward`, and `submit_checkpoint` actions plus the `get_staked_balance` query. `examples/vault.luxa` contains a variant of the same example.

The two variants differ slightly: the `.lx` version caps the reward at the currently staked total (`min(final_reward, total_staked)`), while `.luxa` emits the uncapped reward. Check which variant matches your desired economic behavior.

## Quick Start

From the `compiler/` directory:

```powershell
cargo run -- examples/vault.lx
cargo run -- examples/vault.lx --json
cargo run -- examples/vault.lx --diagnostics
```

To build and run tests:

```powershell
cargo build
cargo test
```
