//! Type checker di LX: gira dopo `check.rs` (che risolve i nomi) e prima dei
//! generatori. Dà un tipo a ogni espressione e riporta gli errori *a livello LX*,
//! invece di lasciarli emergere come errori del Rust/Solidity generato.
//!
//! Principi:
//! - Nessuna conversione implicita tra `u64` e `u256` (su CosmWasm sono tipi Rust
//!   diversi): servono `u256(x)` / `u64(x)`. Un letterale intero si adatta al tipo
//!   atteso; un `fixed` richiede un letterale decimale (`2.0`).
//! - La moltiplicazione/divisione `fixed` e' accettata solo nelle forme che i
//!   generatori sanno scalare correttamente (vedi `scalable`), altrimenti il
//!   contratto compilerebbe ma con la scala sbagliata.
//! - Le regole rispecchiano cio' che i generatori sanno davvero compilare
//!   (niente `u128`, niente indicizzazione di `list`, ecc.): meglio un errore
//!   chiaro qui che un errore criptico nel codice generato.

use std::collections::HashMap;

use crate::ast::*;
use crate::stdlib;

#[derive(Debug, Clone, PartialEq)]
enum Ty {
    U64,
    U128,
    U256,
    /// `fixed` e `confidence`: interi scalati di 10^18
    Fixed,
    Bool,
    Address,
    Str,
    Bytes32,
    Map(Box<Ty>, Box<Ty>),
    List(Box<Ty>),
    Tuple(Vec<Ty>),
    /// Letterale intero non ancora legato a un tipo (si adatta al contesto).
    IntLit,
    /// Errore gia' riportato: silenzia gli errori a cascata.
    Err,
}

impl Ty {
    fn is_int(&self) -> bool {
        matches!(self, Ty::U64 | Ty::U128 | Ty::U256)
    }
    fn is_numeric(&self) -> bool {
        self.is_int() || matches!(self, Ty::Fixed)
    }
    fn is_num_or_lit(&self) -> bool {
        self.is_numeric() || matches!(self, Ty::IntLit)
    }
    fn name(&self) -> String {
        match self {
            Ty::U64 => "u64".into(),
            Ty::U128 => "u128".into(),
            Ty::U256 => "u256".into(),
            Ty::Fixed => "fixed".into(),
            Ty::Bool => "bool".into(),
            Ty::Address => "address".into(),
            Ty::Str => "string".into(),
            Ty::Bytes32 => "bytes32".into(),
            Ty::IntLit => "integer".into(),
            Ty::Err => "?".into(),
            Ty::Map(k, v) => format!("map[{}]{}", k.name(), v.name()),
            Ty::List(e) => format!("list[{}]", e.name()),
            Ty::Tuple(ts) => {
                format!("({})", ts.iter().map(Ty::name).collect::<Vec<_>>().join(", "))
            }
        }
    }
}

fn lower(t: &Type) -> Result<Ty, String> {
    Ok(match t {
        Type::Simple(s) => match s.as_str() {
            "u64" => Ty::U64,
            "u128" => Ty::U128,
            "u256" => Ty::U256,
            "fixed" | "confidence" => Ty::Fixed,
            "bool" => Ty::Bool,
            "address" => Ty::Address,
            "string" => Ty::Str,
            "bytes32" => Ty::Bytes32,
            other => return Err(format!("unknown type `{other}`")),
        },
        Type::Map(k, v) => Ty::Map(Box::new(lower(k)?), Box::new(lower(v)?)),
        Type::List(e) => Ty::List(Box::new(lower(e)?)),
        Type::Tuple(ts) => Ty::Tuple(ts.iter().map(lower).collect::<Result<_, _>>()?),
    })
}

/// Tipi che i generatori non sanno compilare, a qualsiasi profondita'.
fn unsupported(ty: &Ty) -> Option<String> {
    match ty {
        Ty::U128 => Some("`u128` is not supported by the CosmWasm code generator; use `u256`".into()),
        Ty::Map(k, v) => unsupported(k).or_else(|| unsupported(v)),
        Ty::List(e) => unsupported(e),
        Ty::Tuple(ts) => ts.iter().find_map(unsupported),
        _ => None,
    }
}

fn assignable(from: &Ty, to: &Ty) -> bool {
    from == to || *from == Ty::Err || *to == Ty::Err || (*from == Ty::IntLit && to.is_int())
}

fn hint(from: &Ty, to: &Ty) -> String {
    if *from == Ty::IntLit && *to == Ty::Fixed {
        " (a `fixed` value requires a decimal literal, e.g. `2.0`)".into()
    } else if from.is_int() && to.is_int() {
        format!(" (no implicit conversion: use `{}(...)`)", to.name())
    } else if from.is_num_or_lit() && to.is_numeric() {
        " (`fixed` and integers are not implicitly converted)".into()
    } else {
        String::new()
    }
}

fn unify(l: &Ty, r: &Ty) -> Option<Ty> {
    if l == r {
        Some(l.clone())
    } else if *l == Ty::IntLit && r.is_int() {
        Some(r.clone())
    } else if *r == Ty::IntLit && l.is_int() {
        Some(l.clone())
    } else {
        None
    }
}

/// Firma tipizzata delle funzioni della stdlib (gli helper generati usano `Uint256`/`uint256`).
fn std_sig(f: &stdlib::StdFn) -> (Vec<Ty>, Ty) {
    match (f.module, f.name) {
        ("math", "sqrt") | ("math", "abs") => (vec![Ty::U256], Ty::U256),
        ("math", _) => (vec![Ty::U256, Ty::U256], Ty::U256),
        ("string", "concat") => (vec![Ty::Str, Ty::Str], Ty::Str),
        _ => (vec![Ty::Str], Ty::U256), // string::len
    }
}

/// L'ultima istruzione garantisce un `return` su ogni percorso?
fn always_returns(stmts: &[Stmt]) -> bool {
    match stmts.last().map(|s| &s.kind) {
        Some(StmtKind::Return(_)) => true,
        Some(StmtKind::If { then_branch, else_branch: Some(eb), .. }) => {
            always_returns(then_branch) && always_returns(eb)
        }
        _ => false,
    }
}

#[derive(Clone)]
struct LocalInfo {
    ty: Ty,
    mutable: bool,
    param: bool,
}

struct Tc<'a> {
    state: HashMap<&'a str, Ty>,
    consts: HashMap<&'a str, Ty>,
    events: HashMap<&'a str, Vec<Ty>>,
    errs_def: HashMap<&'a str, Vec<Ty>>,
    scopes: Vec<HashMap<&'a str, LocalInfo>>,
    ret: Option<Ty>,
    kind: FnKind,
    ctx: String,
    /// Posizione (riga, colonna) dell'istruzione in esame; (0, 0) = sconosciuta.
    pos: (usize, usize),
    errors: Vec<String>,
}

/// Restituisce tutti i problemi di tipo trovati (vuoto = contratto ben tipato).
pub fn typecheck<'a>(program: &'a Program) -> Vec<String> {
    let c = &program.contract;
    let mut tc = Tc {
        state: HashMap::new(),
        consts: HashMap::new(),
        events: HashMap::new(),
        errs_def: HashMap::new(),
        scopes: Vec::new(),
        ret: None,
        kind: FnKind::Action,
        ctx: String::new(),
        pos: (0, 0),
        errors: Vec::new(),
    };

    for v in &c.state_vars {
        tc.ctx = format!("state `{}`", v.name);
        tc.pos = (v.line, v.col);
        let ty = tc.state_ty(&v.ty);
        tc.state.insert(v.name.as_str(), ty);
    }

    for k in &c.constants {
        tc.ctx = format!("constant `{}`", k.name);
        tc.pos = (k.line, k.col);
        let ty = tc.value_ty(&k.ty);
        let ok = match (&ty, &k.value) {
            (Ty::Err, _) => true,
            (Ty::Fixed, Expr::FloatLit(_)) | (Ty::Fixed, Expr::IntLit(_)) => true,
            (t, Expr::IntLit(_)) if t.is_int() => true,
            (Ty::Str, Expr::StrLit(_)) | (Ty::Bool, Expr::BoolLit(_)) => true,
            _ => false,
        };
        if !ok {
            tc.err(format!("a `{}` constant value must be a literal of the same type", ty.name()));
        }
        tc.consts.insert(k.name.as_str(), ty);
    }

    for ev in &c.events {
        tc.ctx = format!("event `{}`", ev.name);
        let tys: Vec<Ty> = ev
            .fields
            .iter()
            .map(|p| {
                tc.pos = (p.line, p.col);
                tc.value_ty(&p.ty)
            })
            .collect();
        tc.events.insert(ev.name.as_str(), tys);
    }
    for er in &c.errors {
        tc.ctx = format!("error `{}`", er.name);
        let tys: Vec<Ty> = er
            .fields
            .iter()
            .map(|p| {
                tc.pos = (p.line, p.col);
                tc.value_ty(&p.ty)
            })
            .collect();
        tc.errs_def.insert(er.name.as_str(), tys);
    }

    for f in c.init.iter().chain(c.actions.iter()).chain(c.queries.iter()) {
        tc.ctx = format!("{:?} `{}`", f.kind, f.name);
        tc.pos = (f.line, f.col);
        tc.kind = f.kind;
        tc.scopes = vec![HashMap::new()];
        for p in &f.params {
            tc.pos = (p.line, p.col);
            let ty = tc.value_ty(&p.ty);
            tc.declare(p.name.as_str(), ty, false, true);
        }
        tc.pos = (f.line, f.col);
        tc.ret = match &f.ret_type {
            Some(Type::Tuple(ts)) => Some(Ty::Tuple(ts.iter().map(|t| tc.value_ty(t)).collect())),
            Some(t) => Some(tc.value_ty(t)),
            None => None,
        };
        match (f.kind, &f.ret_type) {
            (FnKind::Query, None) => {
                tc.err("a query must declare a return type (`-> type`)");
            }
            (FnKind::Query, Some(_)) => {}
            (_, Some(_)) => tc.err("only `query` functions can declare `-> type`"),
            _ => {}
        }
        for s in &f.body {
            tc.stmt(s);
        }
        tc.pos = (f.line, f.col);
        if f.kind == FnKind::Query && !always_returns(&f.body) {
            tc.err("not all code paths return a value; end with `return ...;`");
        }
    }

    tc.errors
}

impl<'a> Tc<'a> {
    fn err(&mut self, msg: impl AsRef<str>) {
        let m = if self.pos.0 > 0 {
            format!("{}:{}: {}: {}", self.pos.0, self.pos.1, self.ctx, msg.as_ref())
        } else {
            format!("{}: {}", self.ctx, msg.as_ref())
        };
        self.errors.push(m);
    }

    // ---- tipi dichiarati --------------------------------------------------

    /// Tipo di una variabile di stato: le map sono ammesse, ma solo semplici.
    fn state_ty(&mut self, t: &Type) -> Ty {
        let ty = match lower(t) {
            Ok(ty) => ty,
            Err(e) => {
                self.err(e);
                return Ty::Err;
            }
        };
        if let Some(m) = unsupported(&ty) {
            self.err(m);
            return Ty::Err;
        }
        if let Ty::Map(_, v) = &ty {
            match &**v {
                Ty::Map(..) | Ty::List(..) => {
                    self.err("nested maps and maps of lists are not supported by the CosmWasm code generator");
                    return Ty::Err;
                }
                Ty::Address => {
                    self.err("`map[K]address` is not supported: CosmWasm `Addr` has no default value for missing keys");
                    return Ty::Err;
                }
                _ => {}
            }
        }
        ty
    }

    /// Tipo di un valore (parametro, campo, `let`, ritorno): niente `map`.
    fn value_ty(&mut self, t: &Type) -> Ty {
        let ty = match lower(t) {
            Ok(ty) => ty,
            Err(e) => {
                self.err(e);
                return Ty::Err;
            }
        };
        fn has_map(t: &Ty) -> bool {
            match t {
                Ty::Map(..) => true,
                Ty::List(e) => has_map(e),
                Ty::Tuple(ts) => ts.iter().any(has_map),
                _ => false,
            }
        }
        if has_map(&ty) {
            self.err("`map` values are only allowed as state variables");
            return Ty::Err;
        }
        if let Some(m) = unsupported(&ty) {
            self.err(m);
            return Ty::Err;
        }
        ty
    }

    // ---- scope ------------------------------------------------------------

    fn local(&self, name: &str) -> Option<&LocalInfo> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    fn declare(&mut self, name: &'a str, ty: Ty, mutable: bool, param: bool) {
        let dup = self.scopes.last().map_or(false, |s| s.contains_key(name));
        if dup {
            self.err(format!("`{name}` is already declared in this block"));
            return;
        }
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name, LocalInfo { ty, mutable, param });
        }
    }

    fn scoped(&mut self, stmts: &'a [Stmt]) {
        self.scopes.push(HashMap::new());
        for s in stmts {
            self.stmt(s);
        }
        self.scopes.pop();
    }

    // ---- controlli di assegnabilita' ----------------------------------------

    fn assign_check(&mut self, from: &Ty, to: &Ty, what: &str) {
        if assignable(from, to) {
            return;
        }
        let h = hint(from, to);
        self.err(format!("{what}: expected `{}`, found `{}`{h}", to.name(), from.name()));
    }

    fn args_check(&mut self, what: &str, params: &[Ty], args: &'a [Expr]) {
        if args.len() != params.len() {
            self.err(format!("{what} requires {} arguments, but {} were provided", params.len(), args.len()));
            for a in args {
                self.expr(a);
            }
            return;
        }
        for (a, p) in args.iter().zip(params) {
            let t = self.expr(a);
            self.assign_check(&t, p, &format!("argument to {what}"));
        }
    }

    // ---- istruzioni -----------------------------------------------------------

    fn stmt(&mut self, s: &'a Stmt) {
        self.pos = (s.line, s.col);
        match &s.kind {
            StmtKind::Let { name, ty, mutable, value } => {
                let vt = self.expr(value);
                let decl = match ty {
                    Some(t) => {
                        let d = self.value_ty(t);
                        self.assign_check(&vt, &d, &format!("`let {name}`"));
                        d
                    }
                    // `let x = 5;` -> u256 (come i generatori)
                    None if vt == Ty::IntLit => Ty::U256,
                    None => vt,
                };
                self.declare(name.as_str(), decl, *mutable, false);
            }
            StmtKind::Verify { cond, message } => {
                let ct = self.expr(cond);
                if !assignable(&ct, &Ty::Bool) {
                    self.err(format!("the `verify` condition must be `bool`, found `{}`", ct.name()));
                }
                let declared = match message {
                    Expr::Call(c, args) => match &**c {
                        Expr::Ident(n) => self
                            .errs_def
                            .get(n.as_str())
                            .cloned()
                            .map(|tys| (n.as_str(), tys, args)),
                        _ => None,
                    },
                    _ => None,
                };
                match declared {
                    Some((n, tys, args)) => self.args_check(&format!("errore `{n}`"), &tys, args),
                    None => {
                        let mt = self.expr(message);
                        if !assignable(&mt, &Ty::Str) {
                            self.err(format!(
                                "the `verify` message must be a string or a declared `error`, found `{}`",
                                mt.name()
                            ));
                        }
                    }
                }
            }
            StmtKind::Emit { name, args } => {
                if self.kind == FnKind::Query {
                    self.err("queries cannot emit events");
                }
                match self.events.get(name.as_str()).cloned() {
                    Some(tys) => self.args_check(&format!("event `{name}`"), &tys, args),
                    None => {
                        for a in args {
                            self.expr(a);
                        }
                    }
                }
            }
            StmtKind::Return(v) => self.return_stmt(v.as_ref()),
            StmtKind::Assign { target, op, value } => self.assign_stmt(target, op, value),
            StmtKind::If { cond, then_branch, else_branch } => {
                let ct = self.expr(cond);
                if !assignable(&ct, &Ty::Bool) {
                    self.err(format!("the `if` condition must be `bool`, found `{}`", ct.name()));
                }
                self.scoped(then_branch);
                if let Some(eb) = else_branch {
                    self.scoped(eb);
                }
            }
            StmtKind::ExprStmt(e) => match e {
                Expr::Call(c, args) if matches!(&**c, Expr::Ident(n) if n == "transfer") => {
                    if self.kind == FnKind::Query {
                        self.err("queries cannot call `transfer`");
                    }
                    self.args_check("`transfer`", &[Ty::Address, Ty::U256], args);
                }
                Expr::Call(..) => {
                    self.expr(e);
                }
                other => {
                    self.expr(other);
                    self.err("expression has no effect; use it in an assignment, `let`, `verify`, or `return`");
                }
            },
        }
    }

    fn return_stmt(&mut self, v: Option<&'a Expr>) {
        match (v, self.kind) {
            (Some(e), FnKind::Query) => match (e, self.ret.clone()) {
                (Expr::Tuple(items), Some(Ty::Tuple(tys))) if items.len() == tys.len() => {
                    for (it, t) in items.iter().zip(&tys) {
                        let a = self.expr(it);
                        self.assign_check(&a, t, "tuple return element");
                    }
                }
                (Expr::Tuple(items), _) => {
                    // arita'/uso scorretto: gia' segnalato da `check.rs`
                    for it in items {
                        self.expr(it);
                    }
                }
                (e, Some(rt)) => {
                    let a = self.expr(e);
                    self.assign_check(&a, &rt, "return value");
                }
                (e, None) => {
                    self.expr(e);
                }
            },
            (Some(e), _) => {
                self.expr(e);
                self.err("only `query` functions return a value");
            }
            (None, FnKind::Query) => self.err("`return;` has no value in a query"),
            (None, _) => {}
        }
    }

    fn assign_stmt(&mut self, target: &'a Expr, op: &str, value: &'a Expr) {
        let vt = self.expr(value);
        let Some(tt) = self.target(target) else { return };
        if tt == Ty::Err || vt == Ty::Err {
            return;
        }
        if op == "=" {
            self.assign_check(&vt, &tt, "assegnazione");
            return;
        }
        if !tt.is_numeric() {
            self.err(format!("`{op}` requires a numeric type; the target is `{}`", tt.name()));
            return;
        }
        let fixed_involved = tt == Ty::Fixed || vt == Ty::Fixed;
        if (op == "*=" || op == "/=") && fixed_involved {
            self.err(format!(
                "`{op}` with `fixed` values does not scale correctly; write `x = x {} y` where `y` is a decimal literal or a `fixed` constant",
                &op[..1]
            ));
            return;
        }
        if unify(&tt, &vt).is_none() {
            let h = hint(&vt, &tt);
            self.err(format!("`{op}`: target `{}` and value `{}` are incompatible{h}", tt.name(), vt.name()));
        }
    }

    /// Tipo del bersaglio di un'assegnazione (None se gia' segnalato/invalido).
    fn target(&mut self, t: &'a Expr) -> Option<Ty> {
        match t {
            Expr::Ident(n) => {
                if let Some(info) = self.local(n).cloned() {
                    if info.param {
                        self.err(format!("`{n}` is a parameter and cannot be assigned to; copy it into a `mut let`"));
                        return None;
                    }
                    if !info.mutable {
                        self.err(format!("`{n}` is immutable; declare it with `mut let`"));
                        return None;
                    }
                    return Some(info.ty);
                }
                match self.state.get(n.as_str()).cloned() {
                    Some(Ty::Map(..)) => {
                        self.err(format!("`{n}` is a map; assign to a key instead, e.g. `{n}[key] = value`"));
                        None
                    }
                    Some(ty) => {
                        if self.kind == FnKind::Query {
                            self.err(format!("queries cannot modify state (`{n}`)"));
                        }
                        Some(ty)
                    }
                    None => None, // costanti/builtin/ignoti: gia' segnalato da `check.rs`
                }
            }
            Expr::Index(b, i) => self.index(b, i, true),
            _ => {
                self.err("invalid assignment target");
                None
            }
        }
    }

    // ---- espressioni ------------------------------------------------------------

    fn expr(&mut self, e: &'a Expr) -> Ty {
        match e {
            Expr::IntLit(_) => Ty::IntLit,
            Expr::FloatLit(_) => Ty::Fixed,
            Expr::StrLit(_) => Ty::Str,
            Expr::BoolLit(_) => Ty::Bool,
            Expr::Ident(n) => self.ident(n),
            Expr::Path(p) => {
                self.err(format!("`{0}` can only be used as a function: `{0}(...)`", p.join("::")));
                Ty::Err
            }
            Expr::Field(b, f) => {
                self.expr(b);
                self.err(format!("field access `.{f}` is not supported: LX has no structs"));
                Ty::Err
            }
            Expr::Index(b, i) => self.index(b, i, false).unwrap_or(Ty::Err),
            Expr::Call(c, args) => self.call(c, args),
            Expr::Unary(op, inner) => {
                let t = self.expr(inner);
                match op.as_str() {
                    "!" => {
                        if !assignable(&t, &Ty::Bool) {
                            self.err(format!("`!` requires `bool`, found `{}`", t.name()));
                        }
                        Ty::Bool
                    }
                    _ => {
                        if t != Ty::Err {
                            self.err("unary `-` is not supported: on-chain numbers are unsigned");
                        }
                        Ty::Err
                    }
                }
            }
            Expr::Binary(l, op, r) => self.binary(op, l, r),
            Expr::Grouping(inner) => self.expr(inner),
            Expr::Tuple(items) => {
                // le tuple fuori da `return` sono gia' rifiutate da `check.rs`
                for it in items {
                    self.expr(it);
                }
                Ty::Err
            }
        }
    }

    fn ident(&mut self, n: &str) -> Ty {
        match n {
            "sender" | "caller" | "value" => {
                if self.kind == FnKind::Query {
                    self.err(format!(
                        "`{n}` is not available in queries (CosmWasm queries do not receive `info`); pass it as a parameter"
                    ));
                }
                return if n == "value" { Ty::U256 } else { Ty::Address };
            }
            "height" | "time" => return Ty::U64,
            _ => {}
        }
        if let Some(info) = self.local(n) {
            return info.ty.clone();
        }
        if let Some(t) = self.consts.get(n) {
            return t.clone();
        }
        if let Some(t) = self.state.get(n).cloned() {
            if matches!(t, Ty::Map(..)) {
                self.err(format!("`{n}` is a map; access it with a key, `{n}[key]`"));
                return Ty::Err;
            }
            return t;
        }
        self.err(format!("unknown identifier `{n}` or identifier is out of scope"));
        Ty::Err
    }

    /// `base[idx]`. `write` = e' il bersaglio di un'assegnazione.
    fn index(&mut self, b: &'a Expr, i: &'a Expr, write: bool) -> Option<Ty> {
        let idx = self.expr(i);
        let name = match b {
            Expr::Ident(n) => n.as_str(),
            _ => {
                self.err("nested indexing is not supported by the code generator");
                return None;
            }
        };
        let (base, is_state) = if let Some(info) = self.local(name) {
            (info.ty.clone(), false)
        } else if let Some(t) = self.state.get(name) {
            (t.clone(), true)
        } else {
            self.err(format!("unknown identifier `{name}` or identifier is out of scope"));
            return None;
        };
        if write && is_state && self.kind == FnKind::Query {
            self.err(format!("queries cannot modify state (`{name}`)"));
        }
        match base {
            Ty::Map(k, v) => {
                self.assign_check(&idx, &k, &format!("chiave di `{name}`"));
                Some(*v)
            }
            Ty::List(_) => {
                self.err(format!("indexing the `list` `{name}` is not yet supported by the code generator"));
                None
            }
            Ty::Err => None,
            other => {
                self.err(format!("`{name}` has type `{}` and cannot be indexed", other.name()));
                None
            }
        }
    }

    fn call(&mut self, c: &'a Expr, args: &'a [Expr]) -> Ty {
        match c {
            Expr::Ident(n) => match n.as_str() {
                "fibo" => {
                    self.args_check("`fibo`", &[Ty::U64], args);
                    Ty::U256
                }
                "transfer" => {
                    for a in args {
                        self.expr(a);
                    }
                    self.err("`transfer` does not return a value; use it as a statement");
                    Ty::Err
                }
                "u64" | "u256" => {
                    if args.len() != 1 {
                        self.err(format!("`{n}` requires 1 argument, but {} were provided", args.len()));
                    } else {
                        let t = self.expr(&args[0]);
                        if !(t.is_int() || t == Ty::IntLit || t == Ty::Err) {
                            self.err(format!("`{n}(x)` only converts integers, found `{}`", t.name()));
                        }
                    }
                    if n == "u64" { Ty::U64 } else { Ty::U256 }
                }
                _ => {
                    // funzione sconosciuta / errore fuori da `verify`: gia' segnalato da `check.rs`
                    for a in args {
                        self.expr(a);
                    }
                    Ty::Err
                }
            },
            Expr::Path(p) => match stdlib::resolve(p) {
                Some(f) => {
                    let (params, ret) = std_sig(f);
                    self.args_check(&format!("`{}`", p.join("::")), &params, args);
                    ret
                }
                None => {
                    for a in args {
                        self.expr(a);
                    }
                    Ty::Err
                }
            },
            _ => {
                self.err("unsupported call");
                Ty::Err
            }
        }
    }

    /// Operando a virgola fissa che i generatori sanno scalare (identico a
    /// `fixed_operand` nei due codegen): letterale decimale o costante `fixed`.
    fn scalable(&self, e: &Expr) -> bool {
        match e {
            Expr::FloatLit(_) => true,
            Expr::Ident(n) => self.consts.get(n.as_str()) == Some(&Ty::Fixed),
            Expr::Grouping(i) => self.scalable(i),
            _ => false,
        }
    }

    fn mismatch(&mut self, op: &str, l: &Ty, r: &Ty) {
        let h = if (*l == Ty::IntLit && *r == Ty::Fixed) || (*l == Ty::Fixed && *r == Ty::IntLit) {
            " (`fixed` requires a decimal literal, e.g. `2.0`)"
        } else if l.is_int() && r.is_int() {
            " (no implicit conversion: use `u256(x)` or `u64(x)`)"
        } else if l.is_numeric() && r.is_numeric() {
            " (`fixed` and integers cannot be mixed)"
        } else {
            ""
        };
        self.err(format!("incompatible operands for `{op}`: `{}` and `{}`{h}", l.name(), r.name()));
    }

    fn binary(&mut self, op: &str, le: &'a Expr, re: &'a Expr) -> Ty {
        let l = self.expr(le);
        let r = self.expr(re);
        let is_cmp = matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=");
        let logic = matches!(op, "&&" | "||");
        if l == Ty::Err || r == Ty::Err {
            return if is_cmp || logic { Ty::Bool } else { Ty::Err };
        }
        match op {
            "&&" | "||" => {
                if l != Ty::Bool || r != Ty::Bool {
                    self.err(format!("`{op}` requires two `bool` values, found `{}` and `{}`", l.name(), r.name()));
                }
                Ty::Bool
            }
            "==" | "!=" => {
                match unify(&l, &r) {
                    Some(t) => {
                        let ok = t.is_num_or_lit()
                            || matches!(t, Ty::Bool | Ty::Address | Ty::Str | Ty::Bytes32);
                        if !ok {
                            self.err(format!("`{op}` is not defined for `{}`", t.name()));
                        }
                    }
                    None => self.mismatch(op, &l, &r),
                }
                Ty::Bool
            }
            "<" | ">" | "<=" | ">=" => {
                match unify(&l, &r) {
                    Some(t) if t.is_num_or_lit() => {}
                    Some(t) => self.err(format!("`{op}` requires numbers, found `{}`", t.name())),
                    None => self.mismatch(op, &l, &r),
                }
                Ty::Bool
            }
            "+" | "-" => match unify(&l, &r) {
                Some(t) if t.is_num_or_lit() => t,
                Some(t) => {
                    self.err(format!("`{op}` requires numbers, found `{}` (use `string::concat` for strings)", t.name()));
                    Ty::Err
                }
                None => {
                    self.mismatch(op, &l, &r);
                    Ty::Err
                }
            },
            "%" => match unify(&l, &r) {
                Some(t) if t.is_int() || t == Ty::IntLit => t,
                Some(t) => {
                    self.err(format!("`%` requires integers, found `{}`", t.name()));
                    Ty::Err
                }
                None => {
                    self.mismatch(op, &l, &r);
                    Ty::Err
                }
            },
            "*" | "/" => self.muldiv(op, le, re, &l, &r),
            other => {
                self.err(format!("unknown operator `{other}`"));
                Ty::Err
            }
        }
    }

    /// `*` e `/` con la semantica a virgola fissa dei generatori:
    /// - per un operando "scalabile" (`1.5`, costante `fixed`) il risultato ha il tipo dell'altro lato;
    /// - `fixed * intero` e `fixed / intero` sono operazioni grezze valide (risultato `fixed`);
    /// - `fixed * fixed` / `intero / fixed` non scalabili darebbero la scala sbagliata: errore.
    fn muldiv(&mut self, op: &str, le: &Expr, re: &Expr, l: &Ty, r: &Ty) -> Ty {
        if self.scalable(re) && l.is_num_or_lit() {
            return l.clone();
        }
        if op == "*" && self.scalable(le) && r.is_num_or_lit() {
            return r.clone();
        }
        let l_int = l.is_int() || *l == Ty::IntLit;
        let r_int = r.is_int() || *r == Ty::IntLit;
        if l_int && r_int {
            return match unify(l, r) {
                Some(t) => t,
                None => {
                    self.mismatch(op, l, r);
                    Ty::Err
                }
            };
        }
        if *l == Ty::Fixed && r_int {
            return Ty::Fixed;
        }
        if op == "*" && l_int && *r == Ty::Fixed {
            return Ty::Fixed;
        }
        if l.is_numeric() && r.is_numeric() {
            self.err(format!(
                "`{op}` between non-constant `{}` and `{}` values would produce the wrong scale; multiply/divide by a decimal literal or a `fixed` constant",
                l.name(),
                r.name()
            ));
        } else {
            self.mismatch(op, l, r);
        }
        Ty::Err
    }
}