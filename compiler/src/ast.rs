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
    /// Source position (line, column) of each `use`, parallel to `uses`.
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
    /// 1-based position of the name in the declaration; 0 = synthetic.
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
    /// 1-based position of the name in the declaration; 0 = synthetic.
    pub line: usize,
    pub col: usize,
    pub name: String,
    pub ty: Type,
    pub value: Expr,
}

#[derive(Debug, Clone, Serialize)]
pub struct EventDef {
    /// 1-based position of the name in the declaration; 0 = synthetic.
    pub line: usize,
    pub col: usize,
    pub name: String,
    pub fields: Vec<Param>,
}

/// `error InsufficientStake(have: u256, need: u256);` — typed error,
/// usable as the message in `verify`: `verify cond, InsufficientStake(a, b);`
#[derive(Debug, Clone, Serialize)]
pub struct ErrorDef {
    /// 1-based position of the name in the declaration; 0 = synthetic.
    pub line: usize,
    pub col: usize,
    pub name: String,
    pub fields: Vec<Param>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Param {
    /// 1-based position of the name in the declaration; 0 = synthetic.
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
    /// `(T1, T2, ...)` — at least 2 elements. Allowed only as the return
    /// type of a `query` (see `check.rs`).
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

/// A statement with its source position (1-based; 0 = synthetic, i.e.
/// compiler-generated). `kind` is flattened in JSON serialization so
/// existing JSON keys (`Let`, `Verify`, ...) remain unchanged.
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
    /// `(a, b, c)` — at least 2 elements. Allowed only as the direct operand
    /// of `return` in a `query` whose return type is a tuple.
    Tuple(Vec<Expr>),
    /// `(expr)` — kept explicit so pretty-printers can round-trip parens if desired.
    Grouping(Box<Expr>),
}