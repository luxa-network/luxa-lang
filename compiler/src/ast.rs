//! AST for LX (.lx), the smart contract language for the LUXA Blockchain.
//!
//! This mirrors the constructs from the LX formal spec: `use`, `contract`,
//! `state`, `constant`, `event`, `init`, `action`, `query`, `verify`, `emit`,
//! `let` / `mut let`, plus expressions and the `map[K]V` / `list[T]` types.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Program {
    pub version: Option<String>,
    /// `use luxa::math;` style imports collected at the top of the file, in
    /// source order. Each entry is the dot-free path segments, e.g.
    /// `["luxa", "math"]`.
    pub uses: Vec<Vec<String>>,
    /// Posizione (riga, colonna) di ogni `use`, parallela a `uses`.
    pub use_pos: Vec<(usize, usize)>,
    pub contract: Contract,
}

#[derive(Debug, Clone, Serialize)]
pub struct Contract {
    pub name: String,
    pub state_vars: Vec<StateVar>,
    pub constants: Vec<Constant>,
    pub events: Vec<EventDef>,
    pub errors: Vec<ErrorDef>,
    pub init: Option<Function>,
    pub actions: Vec<Function>,
    pub queries: Vec<Function>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StateVar {
    /// Posizione (1-based) del nome nella dichiarazione; 0 = sintetica.
    pub line: usize,
    pub col: usize,
    pub name: String,
    pub ty: Type,
    /// LUXA-Lang's formal spec keeps `state { ... }` init-free (values are set
    /// in `init()`), but the sugar `state x: T = v;` seen in later examples
    /// is also accepted, so this is optional.
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Constant {
    /// Posizione (1-based) del nome nella dichiarazione; 0 = sintetica.
    pub line: usize,
    pub col: usize,
    pub name: String,
    pub ty: Type,
    pub value: Expr,
}

#[derive(Debug, Clone, Serialize)]
pub struct EventDef {
    /// Posizione (1-based) del nome nella dichiarazione; 0 = sintetica.
    pub line: usize,
    pub col: usize,
    pub name: String,
    pub fields: Vec<Param>,
}

/// `error InsufficientStake(have: u256, need: u256);` — errore tipizzato,
/// usabile come messaggio di `verify`: `verify cond, InsufficientStake(a, b);`
#[derive(Debug, Clone, Serialize)]
pub struct ErrorDef {
    /// Posizione (1-based) del nome nella dichiarazione; 0 = sintetica.
    pub line: usize,
    pub col: usize,
    pub name: String,
    pub fields: Vec<Param>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Param {
    /// Posizione (1-based) del nome nella dichiarazione; 0 = sintetica.
    pub line: usize,
    pub col: usize,
    pub name: String,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Type {
    /// A plain named type: u64, u256, bool, address, string, bytes32, fixed,
    /// confidence, or a user-defined struct name.
    Simple(String),
    /// `map[K]V`
    Map(Box<Type>, Box<Type>),
    /// `list[T]`
    List(Box<Type>),
    /// `(T1, T2, ...)` — almeno 2 elementi. Ammessa solo come tipo di
    /// ritorno di una `query` (vedi `check.rs`).
    Tuple(Vec<Type>),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum FnKind {
    Init,
    Action,
    Query,
}

#[derive(Debug, Clone, Serialize)]
pub struct Function {
    pub line: usize,
    pub col: usize,
    pub kind: FnKind,
    pub name: String,
    pub params: Vec<Param>,
    pub ret_type: Option<Type>,
    pub body: Vec<Stmt>,
}

/// Un'istruzione con la sua posizione nel sorgente (1-based; 0 = sintetica,
/// cioe' generata dal compilatore). `kind` e' serializzato in linea (`flatten`),
/// quindi le chiavi JSON esistenti (`Let`, `Verify`, ...) restano al loro posto.
#[derive(Debug, Clone, Serialize)]
pub struct Stmt {
    #[serde(flatten)]
    pub kind: StmtKind,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, Serialize)]
pub enum StmtKind {
    /// `let x: T = expr;` / `mut let x: T = expr;` (type is optional: `let x = expr;`)
    Let { name: String, ty: Option<Type>, mutable: bool, value: Expr },
    /// `verify cond, "message";` — the message expr is usually a string
    /// literal but may be an error-constructor call, e.g. `InsufficientStake(a, b)`.
    Verify { cond: Expr, message: Expr },
    /// `emit EventName(args...);`
    Emit { name: String, args: Vec<Expr> },
    /// `return;` or `return expr;`
    Return(Option<Expr>),
    /// `target = expr;`, `target += expr;`, etc. `op` is "=", "+=", "-=", "*=", "/=".
    Assign { target: Expr, op: String, value: Expr },
    /// `if (cond) { ... } else { ... }` — `else` branch optional.
    If { cond: Expr, then_branch: Vec<Stmt>, else_branch: Option<Vec<Stmt>> },
    /// A bare expression used for its side effect, e.g. a call statement.
    ExprStmt(Expr),
}

#[derive(Debug, Clone, Serialize)]
pub enum Expr {
    IntLit(String),
    FloatLit(String),
    StrLit(String),
    BoolLit(bool),
    Ident(String),
    /// A qualified path with at least one `::`, e.g. `luxa::math::sqrt`.
    /// A bare identifier with no `::` stays `Ident` for backward
    /// compatibility with existing codegen.
    Path(Vec<String>),
    /// `base.field`
    Field(Box<Expr>, String),
    /// `base[index]`
    Index(Box<Expr>, Box<Expr>),
    /// `callee(args...)`
    Call(Box<Expr>, Vec<Expr>),
    Unary(String, Box<Expr>),
    Binary(Box<Expr>, String, Box<Expr>),
    /// `(a, b, c)` — almeno 2 elementi. Ammessa solo come operando diretto di
    /// `return` in una `query` il cui tipo di ritorno e' una tupla.
    Tuple(Vec<Expr>),
    /// `(expr)` — kept explicit so pretty-printers can round-trip parens if desired.
    Grouping(Box<Expr>),
}