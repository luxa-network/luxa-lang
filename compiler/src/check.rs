//! Controllo semantico eseguito tra il parsing e la generazione del codice.
//!
//! Il parser accetta qualsiasi identificatore; qui verifichiamo che ogni nome
//! usato esista davvero, cosi' un contratto "compilato con successo" non
//! contiene piu' nomi non risolti (`caller` scritto male, variabili mancanti...).

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::stdlib;

/// Identificatori predefiniti del linguaggio.
const BUILTIN_IDENTS: &[&str] = &["sender", "caller", "height", "time", "value"];
/// Funzioni predefinite chiamabili per nome.
const BUILTIN_FNS: &[&str] = &["fibo", "transfer", "u64", "u256"];

struct Scope<'a> {
    /// Tipo di ritorno dichiarato della funzione in corso (se c'e').
    ret: Option<&'a Type>,
    names: HashSet<&'a str>,
    /// nome evento -> numero di campi dichiarati
    events: HashMap<&'a str, usize>,
    /// nome errore -> numero di campi dichiarati
    error_defs: HashMap<&'a str, usize>,
    constants: HashSet<&'a str>,
    errors: Vec<String>,
}

/// Restituisce tutti i problemi trovati (vuoto = contratto valido).
pub fn check(program: &Program) -> Vec<String> {
    let c = &program.contract;
    let mut errors = Vec::new();

    for (i, u) in program.uses.iter().enumerate() {
        if !stdlib::known_module(u) {
            let (line, col) = program.use_pos.get(i).copied().unwrap_or((0, 0));
            errors.push(at(&format!("unknown module in `use {};`", u.join("::")), line, col));
        }
    }

    let mut globals: HashSet<&str> = HashSet::new();
    globals.extend(BUILTIN_IDENTS.iter().copied());
    globals.extend(c.state_vars.iter().map(|v| v.name.as_str()));
    globals.extend(c.constants.iter().map(|k| k.name.as_str()));

    // Le tuple non esistono come tipi di stato/parametri/eventi/costanti:
    // Solidity non ha un tipo tupla memorizzabile. Sono ammesse solo come
    // tipo di ritorno di una `query`.
    for v in &c.state_vars {
        let what = at(&format!("state `{}`", v.name), v.line, v.col);
        no_tuple(&v.ty, &what, &mut errors);
        reserved(&v.name, &what, &mut errors);
    }
    for k in &c.constants {
        let what = at(&format!("constant `{}`", k.name), k.line, k.col);
        no_tuple(&k.ty, &what, &mut errors);
        reserved(&k.name, &what, &mut errors);
    }
    for ev in &c.events {
        for p in &ev.fields {
            no_tuple(&p.ty, &at(&format!("event `{}`", ev.name), p.line, p.col), &mut errors);
        }
    }

    let mut seen_errors: HashSet<&str> = HashSet::new();
    for e in &c.errors {
        let what = at(&format!("error `{}`", e.name), e.line, e.col);
        if !seen_errors.insert(e.name.as_str()) {
            errors.push(format!("{what}: declared more than once"));
        }
        if c.events.iter().any(|ev| ev.name == e.name) {
            errors.push(format!("{what}: conflicts with an event name"));
        }
        if BUILTIN_FNS.contains(&e.name.as_str()) {
            errors.push(format!("{what}: name is reserved for a built-in function"));
        }
        for p in &e.fields {
            no_tuple(&p.ty, &at(&format!("error `{}`", e.name), p.line, p.col), &mut errors);
        }
    }
    for ev in &c.events {
        for p in &ev.fields {
            // CosmWasm riserva alla chain le chiavi di attributo che iniziano con `_`.
            if p.name.starts_with('_') {
                errors.push(format!(
                    "{}: field `{}` cannot start with `_` (`_` is reserved by CosmWasm)",
                    at(&format!("event `{}`", ev.name), p.line, p.col),
                    p.name
                ));
            }
        }
    }

    let mut scope = Scope {
        ret: None,
        names: globals.clone(),
        events: c.events.iter().map(|e| (e.name.as_str(), e.fields.len())).collect(),
        error_defs: c.errors.iter().map(|e| (e.name.as_str(), e.fields.len())).collect(),
        constants: c.constants.iter().map(|k| k.name.as_str()).collect(),
        errors: Vec::new(),
    };

    for k in &c.constants {
        expr(&k.value, &mut scope, &at(&format!("constant `{}`", k.name), k.line, k.col));
    }
    for v in &c.state_vars {
        if let Some(d) = &v.default {
            expr(d, &mut scope, &format!("state `{}`", v.name));
        }
    }

    let funcs = c.init.iter().chain(c.actions.iter()).chain(c.queries.iter());
    for f in funcs {
        scope.names = globals.clone();
        scope.names.extend(f.params.iter().map(|p| p.name.as_str()));
        let ctx = format!("{:?} `{}`", f.kind, f.name);
        scope.ret = f.ret_type.as_ref();
        let fctx = at(&ctx, f.line, f.col);
        for p in &f.params {
            let pctx = at(&ctx, p.line, p.col);
            no_tuple(&p.ty, &pctx, &mut errors);
            reserved(&p.name, &pctx, &mut errors);
        }
        if let Some(rt) = &f.ret_type {
            check_ret_type(rt, f.kind, &fctx, &mut errors);
        }
        for s in &f.body {
            stmt(s, &mut scope, &ctx);
        }
    }

    errors.extend(scope.errors);
    errors
}

/// Prefisso `riga:colonna:` al contesto, se la posizione e' nota.
fn at(ctx: &str, line: usize, col: usize) -> String {
    if line > 0 {
        format!("{line}:{col}: {ctx}")
    } else {
        ctx.to_string()
    }
}

fn stmt<'a>(s: &'a Stmt, sc: &mut Scope<'a>, base_ctx: &str) {
    let ctx_owned = at(base_ctx, s.line, s.col);
    let ctx = ctx_owned.as_str();
    match &s.kind {
        StmtKind::Let { name, ty, value, .. } => {
            if let Some(t) = ty {
                let mut errs = Vec::new();
                no_tuple(t, ctx, &mut errs);
                sc.errors.extend(errs);
            }
            expr(value, sc, ctx);
            let mut errs = Vec::new();
            reserved(name, ctx, &mut errs);
            sc.errors.extend(errs);
            sc.names.insert(name.as_str());
        }
        StmtKind::Verify { cond, message } => {
            expr(cond, sc, ctx);
            // `verify c, MioErrore(a, b);` — l'errore deve essere dichiarato e con la giusta arita'.
            let declared = match message {
                Expr::Call(callee, args) => match &**callee {
                    Expr::Ident(n) => sc.error_defs.get(n.as_str()).map(|&want| (n, want, args)),
                    _ => None,
                },
                _ => None,
            };
            match declared {
                Some((n, want, args)) => {
                    if args.len() != want {
                        sc.errors.push(format!(
                            "{ctx}: error `{n}` requires {want} arguments, but {} were provided",
                            args.len()
                        ));
                    }
                    for a in args {
                        expr(a, sc, ctx);
                    }
                }
                None => expr(message, sc, ctx),
            }
        }
        StmtKind::Emit { name, args } => {
            match sc.events.get(name.as_str()).copied() {
                None => sc.errors.push(format!("{ctx}: event `{name}` is not declared")),
                Some(want) if want != args.len() => sc.errors.push(format!(
                    "{ctx}: event `{name}` has {want} fields, but `emit` provides {}",
                    args.len()
                )),
                Some(_) => {}
            }
            for a in args {
                expr(a, sc, ctx);
            }
        }
        StmtKind::Return(Some(Expr::Tuple(items))) => {
            match sc.ret {
                Some(Type::Tuple(tys)) if tys.len() == items.len() => {}
                Some(Type::Tuple(tys)) => sc.errors.push(format!(
                    "{ctx}: `return` provides {} values, but the signature declares {}",
                    items.len(),
                    tys.len()
                )),
                _ => sc.errors.push(format!(
                    "{ctx}: `return (...)` is only allowed in a query with a tuple return type"
                )),
            }
            // Gli elementi si controllano uno a uno (una tupla annidata e' rifiutata da `expr`).
            for it in items {
                expr(it, sc, ctx);
            }
        }
        StmtKind::Return(Some(e)) => {
            if let Some(Type::Tuple(tys)) = sc.ret {
                sc.errors.push(format!(
                    "{ctx}: the signature declares a tuple with {} elements; use `return (a, b, ...);`",
                    tys.len()
                ));
            }
            expr(e, sc, ctx);
        }
        StmtKind::Return(None) => {
            if matches!(sc.ret, Some(Type::Tuple(_))) {
                sc.errors.push(format!("{ctx}: `return;` is invalid in a query that returns a tuple"));
            }
        }
        StmtKind::Assign { target, value, .. } => {
            let root = match target {
                Expr::Ident(n) => Some(n),
                Expr::Index(b, _) => match &**b {
                    Expr::Ident(n) => Some(n),
                    _ => None,
                },
                _ => None,
            };
            if let Some(n) = root {
                if sc.constants.contains(n.as_str()) {
                    sc.errors.push(format!("{ctx}: constant `{n}` cannot be assigned to"));
                }
                if BUILTIN_IDENTS.contains(&n.as_str()) {
                    sc.errors.push(format!("{ctx}: `{n}` is a built-in and cannot be assigned to"));
                }
            }
            expr(target, sc, ctx);
            expr(value, sc, ctx);
        }
        StmtKind::If { cond, then_branch, else_branch } => {
            expr(cond, sc, ctx);
            for s in then_branch {
                stmt(s, sc, base_ctx);
            }
            if let Some(eb) = else_branch {
                for s in eb {
                    stmt(s, sc, base_ctx);
                }
            }
        }
        StmtKind::ExprStmt(e) => expr(e, sc, ctx),
    }
}

fn expr<'a>(e: &'a Expr, sc: &mut Scope<'a>, ctx: &str) {
    match e {
        Expr::IntLit(_) | Expr::FloatLit(_) | Expr::StrLit(_) | Expr::BoolLit(_) => {}
        Expr::Ident(n) => {
            if !sc.names.contains(n.as_str()) {
                sc.errors.push(format!("{ctx}: unknown identifier `{n}`"));
            }
        }
        Expr::Path(p) => {
            if stdlib::resolve(p).is_none() {
                sc.errors.push(format!("{ctx}: unknown path `{}`", p.join("::")));
            }
        }
        Expr::Field(b, _) => expr(b, sc, ctx),
        Expr::Index(b, i) => {
            expr(b, sc, ctx);
            expr(i, sc, ctx);
        }
        Expr::Call(callee, args) => {
            match &**callee {
                Expr::Field(base, field)
                    if matches!(&**base, Expr::Ident(o) if o == "neural") && field == "verify" =>
                {
                    sc.errors.push(format!(
                        "{ctx}: `neural.verify` cannot execute on-chain (the chain is deterministic); verify the proof off-chain"
                    ));
                }
                Expr::Ident(n) => {
                    if sc.error_defs.contains_key(n.as_str()) {
                        sc.errors.push(format!(
                            "{ctx}: `{n}` is an error and can only be used as a `verify` message"
                        ));
                    } else if !BUILTIN_FNS.contains(&n.as_str()) {
                        sc.errors.push(format!("{ctx}: unknown function `{n}`"));
                    }
                    if n == "transfer" && args.len() != 2 {
                        sc.errors.push(format!("{ctx}: `transfer` requires 2 arguments (recipient, amount)"));
                    }
                }
                other => expr(other, sc, ctx),
            }
            for a in args {
                expr(a, sc, ctx);
            }
        }
        Expr::Tuple(_) => sc.errors.push(format!(
            "{ctx}: a tuple is only allowed as a direct `return` operand (not nested or used in `let` or as an argument)"
        )),
        Expr::Unary(_, i) | Expr::Grouping(i) => expr(i, sc, ctx),
        Expr::Binary(l, _, r) => {
            expr(l, sc, ctx);
            expr(r, sc, ctx);
        }
    }
}
/// Rifiuta le tuple (a qualsiasi profondita') in un tipo.
fn no_tuple(ty: &Type, ctx: &str, errors: &mut Vec<String>) {
    match ty {
        Type::Tuple(_) => errors.push(format!(
            "{ctx}: tuple types are only allowed as a query return type"
        )),
        Type::Map(k, v) => {
            no_tuple(k, ctx, errors);
            no_tuple(v, ctx, errors);
        }
        Type::List(e) => no_tuple(e, ctx, errors),
        Type::Simple(_) => {}
    }
}

/// Tipo di ritorno: la tupla e' valida solo al primo livello e solo per le query.
fn check_ret_type(rt: &Type, kind: FnKind, ctx: &str, errors: &mut Vec<String>) {
    match rt {
        Type::Tuple(items) => {
            if kind != FnKind::Query {
                errors.push(format!("{ctx}: only `query` functions can return a tuple"));
            }
            for it in items {
                no_tuple(it, ctx, errors); // niente tuple annidate
            }
        }
        other => no_tuple(other, ctx, errors),
    }
}

/// Un nome utente non puo' coincidere con un identificatore predefinito: il
/// generatore sostituirebbe silenziosamente il builtin (`time`, `height`...).
fn reserved(name: &str, ctx: &str, errors: &mut Vec<String>) {
    if BUILTIN_IDENTS.contains(&name) {
        errors.push(format!(
            "{ctx}: `{name}` is a built-in identifier and cannot be redefined"
        ));
    }
}