//! LX standard library.
//!
//! These are the modules importable with `use luxa::module;` and callable
//! as fully-qualified paths, e.g. `luxa::math::sqrt(x)` or, since a module
//! path only needs to resolve unambiguously, the shorter `math::sqrt(x)`
//! once `use luxa::math;` is in scope.
//!
//! LX's statement/expression bodies are not yet lowered to target code by
//! `codegen_cosmwasm` / `codegen_solidity` (today those only emit message
//! and entry-point scaffolding). So rather than silently doing nothing,
//! this module makes the standard library real in the one place current
//! codegen can use it: each stdlib function actually called anywhere in the
//! program gets a genuine, working helper function emitted into the
//! generated output, ready to be invoked once full body codegen lands.

use crate::ast::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StdFn {
    pub module: &'static str,
    pub name: &'static str,
    pub arity: usize,
    pub doc: &'static str,
}

pub const STD_FUNCTIONS: &[StdFn] = &[
    StdFn { module: "math", name: "sqrt", arity: 1, doc: "Integer square root (Newton's method)" },
    StdFn { module: "math", name: "pow", arity: 2, doc: "pow(base, exp) -> base raised to exp" },
    StdFn { module: "math", name: "min", arity: 2, doc: "Smaller of two values" },
    StdFn { module: "math", name: "max", arity: 2, doc: "Larger of two values" },
    StdFn { module: "math", name: "abs", arity: 1, doc: "Absolute value" },
    StdFn { module: "string", name: "concat", arity: 2, doc: "Concatenate two strings" },
    StdFn { module: "string", name: "len", arity: 1, doc: "Length of a string, in bytes" },
];

/// Every module name the standard library exposes, for validating `use`
/// statements such as `use luxa::math;`.
pub fn known_module(path: &[String]) -> bool {
    match path {
        [m] => STD_FUNCTIONS.iter().any(|f| f.module == m.as_str()),
        [root, m] if root == "luxa" => STD_FUNCTIONS.iter().any(|f| f.module == m.as_str()),
        _ => false,
    }
}

/// Resolves a call path to a known stdlib function. Accepts both the fully
/// qualified `luxa::math::sqrt` and the shorter `math::sqrt`.
pub fn resolve(path: &[String]) -> Option<&'static StdFn> {
    let (module, name) = match path {
        [m, n] => (m.as_str(), n.as_str()),
        [root, m, n] if root == "luxa" => (m.as_str(), n.as_str()),
        _ => return None,
    };
    STD_FUNCTIONS.iter().find(|f| f.module == module && f.name == name)
}

/// Walks the whole program and returns every distinct stdlib function it
/// actually calls, in first-seen order, so codegen emits only what's used.
pub fn used_functions(program: &Program) -> Vec<&'static StdFn> {
    let mut found: Vec<&'static StdFn> = Vec::new();

    fn note(f: &'static StdFn, found: &mut Vec<&'static StdFn>) {
        if !found.iter().any(|x| x.module == f.module && x.name == f.name) {
            found.push(f);
        }
    }

    fn walk_expr(e: &Expr, found: &mut Vec<&'static StdFn>) {
        match e {
            Expr::Call(callee, args) => {
                if let Expr::Path(p) = callee.as_ref() {
                    if let Some(f) = resolve(p) {
                        note(f, found);
                    }
                }
                walk_expr(callee, found);
                for a in args {
                    walk_expr(a, found);
                }
            }
            Expr::Field(b, _) => walk_expr(b, found),
            Expr::Index(b, i) => {
                walk_expr(b, found);
                walk_expr(i, found);
            }
            Expr::Unary(_, e) => walk_expr(e, found),
            Expr::Binary(l, _, r) => {
                walk_expr(l, found);
                walk_expr(r, found);
            }
            Expr::Grouping(e) => walk_expr(e, found),
            Expr::Tuple(items) => {
                for it in items {
                    walk_expr(it, found);
                }
            }
            Expr::IntLit(_) | Expr::FloatLit(_) | Expr::StrLit(_) | Expr::BoolLit(_)
            | Expr::Ident(_) | Expr::Path(_) => {}
        }
    }

    fn walk_stmt(s: &Stmt, found: &mut Vec<&'static StdFn>) {
        match &s.kind {
            StmtKind::Let { value, .. } => walk_expr(value, found),
            StmtKind::Verify { cond, message } => {
                walk_expr(cond, found);
                walk_expr(message, found);
            }
            StmtKind::Emit { args, .. } => {
                for a in args {
                    walk_expr(a, found);
                }
            }
            StmtKind::Return(Some(e)) => walk_expr(e, found),
            StmtKind::Return(None) => {}
            StmtKind::Assign { target, value, .. } => {
                walk_expr(target, found);
                walk_expr(value, found);
            }
            StmtKind::If { cond, then_branch, else_branch } => {
                walk_expr(cond, found);
                for s in then_branch {
                    walk_stmt(s, found);
                }
                if let Some(eb) = else_branch {
                    for s in eb {
                        walk_stmt(s, found);
                    }
                }
            }
            StmtKind::ExprStmt(e) => walk_expr(e, found),
        }
    }

    let c = &program.contract;
    if let Some(init) = &c.init {
        for s in &init.body {
            walk_stmt(s, &mut found);
        }
    }
    for f in c.actions.iter().chain(c.queries.iter()) {
        for s in &f.body {
            walk_stmt(s, &mut found);
        }
    }
    for k in &c.constants {
        walk_expr(&k.value, &mut found);
    }
    for v in &c.state_vars {
        if let Some(d) = &v.default {
            walk_expr(d, &mut found);
        }
    }

    found
}

/// Name of the CosmWasm helper for `f`, e.g. `luxa_math_sqrt`. Codegen must
/// use this for calls so the call site and the emitted helper always match,
/// whether the source wrote `luxa::math::sqrt` or the short `math::sqrt`.
pub fn cosmwasm_name(f: &StdFn) -> String {
    format!("luxa_{}_{}", f.module, f.name)
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Name of the Solidity helper for `f`, e.g. `_luxaMathSqrt`.
pub fn solidity_name(f: &StdFn) -> String {
    format!("_luxa{}{}", capitalize(f.module), capitalize(f.name))
}

/// Rust/CosmWasm source for a free-standing helper function implementing `f`.
/// Uses `Uint256`/`String`, matching the types `codegen_cosmwasm` already
/// maps LX's `u256` and `string` to.
pub fn cosmwasm_helper(f: &StdFn) -> String {
    match (f.module, f.name) {
        ("math", "sqrt") => "\
/// LX stdlib: luxa::math::sqrt (Babylonian method)
pub fn luxa_math_sqrt(x: Uint256) -> Uint256 {
    if x.is_zero() {
        return Uint256::zero();
    }
    let mut z = (x + Uint256::one()) / Uint256::from(2u8);
    let mut y = x;
    while z < y {
        y = z;
        z = (x / z + z) / Uint256::from(2u8);
    }
    y
}
"
        .to_string(),
        ("math", "pow") => "\
/// LX stdlib: luxa::math::pow
/// Panics (aborting the transaction) if the result overflows 256 bits or the
/// exponent does not fit in a u32.
pub fn luxa_math_pow(base: Uint256, exp: Uint256) -> Uint256 {
    let e: u32 = exp.to_string().parse().expect(\"exponent too large\");
    base.pow(e)
}
"
        .to_string(),
        ("math", "min") => "\
/// LX stdlib: luxa::math::min
pub fn luxa_math_min(a: Uint256, b: Uint256) -> Uint256 {
    if a < b { a } else { b }
}
"
        .to_string(),
        ("math", "max") => "\
/// LX stdlib: luxa::math::max
pub fn luxa_math_max(a: Uint256, b: Uint256) -> Uint256 {
    if a > b { a } else { b }
}
"
        .to_string(),
        ("math", "abs") => "\
/// LX stdlib: luxa::math::abs (on-chain values are unsigned, so this is the
/// identity today; revisit once LX gets a signed integer type).
pub fn luxa_math_abs(x: Uint256) -> Uint256 {
    x
}
"
        .to_string(),
        ("string", "concat") => "\
/// LX stdlib: luxa::string::concat
pub fn luxa_string_concat(a: String, b: String) -> String {
    format!(\"{}{}\", a, b)
}
"
        .to_string(),
        ("string", "len") => "\
/// LX stdlib: luxa::string::len
pub fn luxa_string_len(a: String) -> Uint256 {
    Uint256::from(a.len() as u128)
}
"
        .to_string(),
        _ => String::new(),
    }
}

/// Solidity source for an internal helper implementing `f`, meant to be
/// pasted inside the generated contract's body.
pub fn solidity_helper(f: &StdFn) -> String {
    match (f.module, f.name) {
        ("math", "sqrt") => "\
    // LX stdlib: luxa::math::sqrt (Babylonian method)
    function _luxaMathSqrt(uint256 x) internal pure returns (uint256) {
        if (x == 0) return 0;
        uint256 z = (x + 1) / 2;
        uint256 y = x;
        while (z < y) {
            y = z;
            z = (x / z + z) / 2;
        }
        return y;
    }
"
        .to_string(),
        ("math", "pow") => "\
    // LX stdlib: luxa::math::pow
    function _luxaMathPow(uint256 base, uint256 exp) internal pure returns (uint256) {
        return base ** exp;
    }
"
        .to_string(),
        ("math", "min") => "\
    // LX stdlib: luxa::math::min
    function _luxaMathMin(uint256 a, uint256 b) internal pure returns (uint256) {
        return a < b ? a : b;
    }
"
        .to_string(),
        ("math", "max") => "\
    // LX stdlib: luxa::math::max
    function _luxaMathMax(uint256 a, uint256 b) internal pure returns (uint256) {
        return a > b ? a : b;
    }
"
        .to_string(),
        ("math", "abs") => "\
    // LX stdlib: luxa::math::abs (values are unsigned on-chain; identity today)
    function _luxaMathAbs(uint256 x) internal pure returns (uint256) {
        return x;
    }
"
        .to_string(),
        ("string", "concat") => "\
    // LX stdlib: luxa::string::concat
    function _luxaStringConcat(string memory a, string memory b) internal pure returns (string memory) {
        return string.concat(a, b);
    }
"
        .to_string(),
        ("string", "len") => "\
    // LX stdlib: luxa::string::len
    function _luxaStringLen(string memory a) internal pure returns (uint256) {
        return bytes(a).length;
    }
"
        .to_string(),
        _ => String::new(),
    }
}