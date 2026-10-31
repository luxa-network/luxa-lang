pub mod ast;
pub mod check;
pub mod codegen_cosmwasm;
pub mod codegen_solidity;
pub mod fixed;
pub mod lexer;
pub mod parser;
pub mod stdlib;
pub mod typeck;

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompilationResult {
    pub contract_name: String,
    pub cosmwasm_code: String,
    pub solidity_code: String,
    pub ast_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompilationError {
    pub message: String,
    pub line: usize,
    /// Colonna 1-based (0 = sconosciuta). `default` per restare compatibili col JSON precedente.
    #[serde(default)]
    pub column: usize,
}

impl fmt::Display for CompilationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 && self.column > 0 {
            write!(f, "luxac error at line {}:{}: {}", self.line, self.column, self.message)
        } else if self.line > 0 {
            write!(f, "luxac error at line {}: {}", self.line, self.message)
        } else {
            write!(f, "luxac error: {}", self.message)
        }
    }
}

impl std::error::Error for CompilationError {}

/// Esegue il parsing del sorgente .luxa, la verifica semantica/tipi
/// e genera i target CosmWasm (Rust) e Solidity (EVM) assieme all'AST serializzato.
pub fn compile_luxa(source: &str) -> Result<CompilationResult, CompilationError> {
    // 1-2b. Parsing, controllo dei nomi e type checking
    let program = front_end(source).map_err(into_error)?;

    // 3. Generazione Codice Target
    let cosmwasm_code = codegen_cosmwasm::generate(&program);
    let solidity_code = codegen_solidity::generate(&program);

    // 4. Serializzazione AST in JSON formattato
    let ast_json = serde_json::to_string_pretty(&program).map_err(|e| CompilationError {
        message: format!("AST serialization failed: {e}"),
        line: 0,
        column: 0,
    })?;

    Ok(CompilationResult {
        contract_name: program.contract.name.clone(),
        cosmwasm_code,
        solidity_code,
        ast_json,
    })
}

/// Legge un prefisso `riga:colonna: ` da un messaggio semantico.
fn split_position(msg: &str) -> Option<(usize, usize, &str)> {
    let mut it = msg.splitn(3, ':');
    let line = it.next()?.parse().ok()?;
    let col = it.next()?.parse().ok()?;
    Some((line, col, it.next()?.trim_start()))
}

/// Un problema riportato dal compilatore, con posizione 1-based (0 = sconosciuta).
/// E' il formato che consuma l'editor (VS Code) per le sottolineature.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: String,
    pub message: String,
    pub line: usize,
    pub column: usize,
}

fn to_diagnostic(problem: &str) -> Diagnostic {
    match split_position(problem) {
        Some((line, column, rest)) => Diagnostic {
            severity: "error".into(),
            message: rest.to_string(),
            line,
            column,
        },
        None => Diagnostic { severity: "error".into(), message: problem.to_string(), line: 0, column: 0 },
    }
}

/// Parsing + nomi + tipi. Si ferma alla prima fase che trova problemi, ma
/// riporta *tutti* i problemi di quella fase.
fn front_end(source: &str) -> Result<ast::Program, Vec<Diagnostic>> {
    let mut program = parser::parse_source(source).map_err(|e| {
        vec![Diagnostic { severity: "error".into(), message: e.message, line: e.line, column: e.col }]
    })?;
    apply_state_defaults(&mut program);

    let problems = check::check(&program);
    if !problems.is_empty() {
        return Err(problems.iter().map(|p| to_diagnostic(p)).collect());
    }
    let type_problems = typeck::typecheck(&program);
    if !type_problems.is_empty() {
        return Err(type_problems.iter().map(|p| to_diagnostic(p)).collect());
    }
    Ok(program)
}

/// Tutti i problemi del sorgente (vuoto = valido), senza generare codice.
pub fn diagnose(source: &str) -> Vec<Diagnostic> {
    match front_end(source) {
        Ok(_) => Vec::new(),
        Err(d) => d,
    }
}

/// La posizione del primo problema diventa `line`/`column`; gli altri
/// mantengono il loro prefisso `riga:colonna:` dentro il messaggio.
fn into_error(diags: Vec<Diagnostic>) -> CompilationError {
    let first = &diags[0];
    let mut parts = vec![first.message.clone()];
    for d in &diags[1..] {
        parts.push(if d.line > 0 {
            format!("{}:{}: {}", d.line, d.column, d.message)
        } else {
            d.message.clone()
        });
    }
    CompilationError { message: parts.join("; "), line: first.line, column: first.column }
}

/// `state x: T = v;` e' zucchero per un'assegnazione all'inizio di `init()`.
/// Senza questo passo il valore iniziale veniva accettato ma mai applicato.
fn apply_state_defaults(program: &mut ast::Program) {
    let defaults: Vec<ast::Stmt> = program
        .contract
        .state_vars
        .iter_mut()
        .filter_map(|v| {
            v.default.take().map(|value| ast::Stmt {
                kind: ast::StmtKind::Assign {
                    target: ast::Expr::Ident(v.name.clone()),
                    op: "=".to_string(),
                    value,
                },
                line: 0,
                col: 0,
            })
        })
        .collect();
    if defaults.is_empty() {
        return;
    }
    match &mut program.contract.init {
        Some(init) => {
            let mut body = defaults;
            body.append(&mut init.body);
            init.body = body;
        }
        None => {
            program.contract.init = Some(ast::Function {
                line: 0,
                col: 0,
                kind: ast::FnKind::Init,
                name: "init".to_string(),
                params: Vec::new(),
                ret_type: None,
                body: defaults,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VAULT: &str = r#"
version = 1.0;
contract TokenVault {
    state { owner: address; balance: u256; }
    init() { owner = caller; balance = 0; }
    action deposit() {
        verify value > 0, "Amount must be greater than zero";
        balance = balance + value;
    }
    action withdraw(amount: u256) {
        verify caller == owner, "Only owner can withdraw";
        verify balance >= amount, "Insufficient vault balance";
        balance = balance - amount;
        transfer(caller, amount);
    }
    query get_balance() -> u256 { return balance; }
}
"#;

    #[test]
    fn vault_compiles_on_both_targets() {
        let r = compile_luxa(VAULT).expect("compile");
        assert!(!r.cosmwasm_code.contains("caller"), "{}", r.cosmwasm_code);
        assert!(!r.solidity_code.contains("caller"), "{}", r.solidity_code);
        assert!(r.cosmwasm_code.contains("BankMsg::Send"));
        assert!(r.solidity_code.contains("call{value: amount}"));
        assert!(r.solidity_code.contains("function deposit() external payable"));
        assert!(r.solidity_code.contains("function withdraw(uint256 amount) external {"));
        let v: serde_json::Value = serde_json::from_str(&r.ast_json).expect("valid json");
        assert_eq!(v["contract"]["name"], "TokenVault");
    }

    const PRICER: &str = r#"
version = 1.0;
use luxa::math;
contract Pricer {
    constant RATE: fixed = 1.5;
    state { total: u256; }
    init() { total = 0; }
    action addSample(x: u256) {
        let s: u256 = math::sqrt(x);
        total = total + s;
    }
    query scaled(x: u256) -> u256 { return x * RATE; }
}
"#;

    #[test]
    fn fixed_point_matches_across_targets() {
        let r = compile_luxa(PRICER).expect("compile");
        assert!(r.cosmwasm_code.contains("pub const RATE: u128 = 1500000000000000000;"));
        assert!(r.solidity_code.contains("uint256 public constant RATE = 1500000000000000000;"));
        assert!(r.cosmwasm_code.contains("FIXED_SCALE"));
        assert!(r.solidity_code.contains("FIXED_SCALE = 1000000000000000000"));
    }

    #[test]
    fn stdlib_call_matches_emitted_helper_on_both_targets() {
        let r = compile_luxa(PRICER).expect("compile");
        assert!(r.cosmwasm_code.contains("luxa_math_sqrt(x)"));
        assert!(r.cosmwasm_code.contains("pub fn luxa_math_sqrt(x: Uint256) -> Uint256"));
        assert!(r.solidity_code.contains("_luxaMathSqrt(x)"));
        assert!(r.solidity_code.contains("function _luxaMathSqrt(uint256 x)"));
    }

    #[test]
    fn fibo_is_capped_at_90_on_both_targets() {
        assert!(codegen_cosmwasm::generate(&parser::parse_source(PRICER).unwrap()).contains("n > 90"));
        assert!(codegen_solidity::generate(&parser::parse_source(PRICER).unwrap()).contains("n > 90"));
    }

    const STATS: &str = r#"
version = 1.0;
contract Stats {
    state { a: u256; b: u256; c: u256; label: string; }
    init() { a = 1; b = 2; c = 3; label = "x"; }
    query get_all() -> (u256, u256, u256) {
        return (a, b, c);
    }
    query describe() -> (string, u64) {
        return (label, height);
    }
}
"#;

    #[test]
    fn tuple_return_compiles_on_both_targets() {
        let r = compile_luxa(STATS).expect("compile");
        assert!(r.solidity_code.contains("function get_all() external view returns (uint256, uint256, uint256)"), "{}", r.solidity_code);
        assert!(r.solidity_code.contains("return (a, b, c);"), "{}", r.solidity_code);
        assert!(r.solidity_code.contains("returns (string memory, uint64)"), "{}", r.solidity_code);
        assert!(r.cosmwasm_code.contains("to_json_binary(&(A.load(deps.storage)?, B.load(deps.storage)?, C.load(deps.storage)?))"), "{}", r.cosmwasm_code);
        assert!(r.cosmwasm_code.contains("env.block.height"), "{}", r.cosmwasm_code);
        let v: serde_json::Value = serde_json::from_str(&r.ast_json).expect("valid json");
        assert!(v["contract"]["queries"][0]["ret_type"]["Tuple"].is_array());
    }

    #[test]
    fn tuple_literals_follow_declared_types() {
        let src = STATS.replace("return (label, height);", "return (label, 7);");
        let r = compile_luxa(&src).expect("compile");
        // il secondo elemento e' dichiarato u64: letterale nudo, non Uint256
        assert!(r.cosmwasm_code.contains("&(LABEL.load(deps.storage)?, 7)"), "{}", r.cosmwasm_code);
    }

    #[test]
    fn tuple_misuse_is_rejected() {
        let arity = STATS.replace("return (a, b, c);", "return (a, b);");
        assert!(compile_luxa(&arity).unwrap_err().message.contains("provides 2 values"));

        let scalar_ret = STATS.replace("return (a, b, c);", "return a;");
        assert!(compile_luxa(&scalar_ret).unwrap_err().message.contains("usa `return (a, b, ...);`"));

        let in_state = STATS.replace("c: u256; label", "c: (u256, u256); label");
        assert!(compile_luxa(&in_state).unwrap_err().message.contains("only allowed as a query return type"));

        let in_let = STATS.replace("return (a, b, c);", "let t = (a, b); return (a, b, c);");
        assert!(compile_luxa(&in_let).unwrap_err().message.contains("direct `return` operand"));

        let single = STATS.replace("(u256, u256, u256)", "(u256,)");
        assert!(compile_luxa(&single).unwrap_err().message.contains("at least 2 elements"));
    }

    const LOGIC: &str = r#"
contract Logic {
    state { a: u256; note: string; }
    init() { a = 1; note = "مرحبا \"x\""; }
    action f(x: u256) {
        verify x > 0 && x < 100 || x == 500, "نطاق غير صالح";
        if (x % 2 == 0) { a = 1; } else if (x % 3 == 0) { a = 2; } else { a = 3; }
    }
}
"#;

    #[test]
    fn logic_ops_modulo_else_if_and_utf8() {
        let r = compile_luxa(LOGIC).expect("compile");
        // && lega piu' forte di ||
        assert!(r.solidity_code.contains("(((x > 0) && (x < 100)) || (x == 500))"), "{}", r.solidity_code);
        assert!(r.cosmwasm_code.contains("&&") && r.cosmwasm_code.contains("||"));
        assert!(r.solidity_code.contains("(x % 2)") && r.cosmwasm_code.contains("% Uint256::from(2u128)"));
        // `else if` -> due rami else annidati
        assert_eq!(r.solidity_code.matches("} else {").count(), 2, "{}", r.solidity_code);
        // UTF-8 intatto, e `unicode"..."` con escape su Solidity
        assert!(r.cosmwasm_code.contains("نطاق غير صالح"), "{}", r.cosmwasm_code);
        assert!(r.solidity_code.contains("unicode\"نطاق غير صالح\""), "{}", r.solidity_code);
        assert!(r.solidity_code.contains("unicode\"مرحبا \\\"x\\\"\""), "{}", r.solidity_code);
    }

    const STAKING: &str = r#"
contract Staking {
    state { stake: map[address]u256; last: map[address]u64; }
    constant COOLDOWN: u64 = 60;
    error InsufficientStake(have: u256, need: u256);
    error Cooldown(remaining: u64);
    event Unstaked(who: address, amount: u256, at: u64)
    action unstake(amount: u256) {
        verify stake[caller] >= amount, InsufficientStake(stake[caller], amount);
        verify time >= last[caller] + COOLDOWN, Cooldown(last[caller] + COOLDOWN - time);
        stake[caller] -= amount;
        last[caller] = time;
        emit Unstaked(caller, amount, time);
    }
}
"#;

    #[test]
    fn errors_event_names_and_time_on_both_targets() {
        let r = compile_luxa(STAKING).expect("compile");
        // Solidity: error dichiarato + revert tipizzato + time uint64
        assert!(r.solidity_code.contains("error InsufficientStake(uint256 have, uint256 need);"), "{}", r.solidity_code);
        assert!(r.solidity_code.contains("revert InsufficientStake(stake[msg.sender], amount);"), "{}", r.solidity_code);
        assert!(r.solidity_code.contains("revert Cooldown("), "{}", r.solidity_code);
        assert!(r.solidity_code.contains("uint64(block.timestamp)"), "{}", r.solidity_code);
        // CosmWasm: helper tipizzato, uso nel verify, time dal blocco
        assert!(r.cosmwasm_code.contains("pub fn err_insufficient_stake(have: Uint256, need: Uint256) -> StdError"), "{}", r.cosmwasm_code);
        assert!(r.cosmwasm_code.contains("format!(\"InsufficientStake(have={}, need={})\", have, need)"), "{}", r.cosmwasm_code);
        assert!(r.cosmwasm_code.contains("return Err(err_insufficient_stake("), "{}", r.cosmwasm_code);
        assert!(r.cosmwasm_code.contains("env.block.time.seconds()"), "{}", r.cosmwasm_code);
        // attributi evento = nomi dei campi
        for key in ["\"who\"", "\"amount\"", "\"at\""] {
            assert!(r.cosmwasm_code.contains(&format!(".add_attribute({key}, ")), "{key}\n{}", r.cosmwasm_code);
        }
        assert!(!r.cosmwasm_code.contains("\"arg0\""));
    }

    #[test]
    fn error_and_builtin_misuse_is_rejected() {
        let msg = |src: String| compile_luxa(&src).unwrap_err().message;
        assert!(msg(STAKING.replace("InsufficientStake(stake[caller], amount)", "InsufficientStake(amount)")).contains("requires 2 arguments"));
        assert!(msg(STAKING.replace("Cooldown(last", "Cooldwn(last")).contains("Cooldwn"));
        assert!(msg(STAKING.replace("stake[caller] -= amount;", "Cooldown(1);")).contains("can only be used as a `verify` message"));
        assert!(msg(STAKING.replace("error Cooldown", "error InsufficientStake(x: u64);\n    error Cooldown")).contains("declared more than once"));
        assert!(msg(STAKING.replace("amount: u256)", "time: u256)")).contains("identificatore predefinito"));
        assert!(msg(STAKING.replace("emit Unstaked(caller, amount, time);", "emit Unstaked(caller, amount);")).contains("ha 3 campi"));
        assert!(msg(STAKING.replace("who: address", "_who: address")).contains("cannot start with `_`"));
    }

    const MIX: &str = r#"
contract Mix {
    state { stake: map[address]u256; last: map[address]u64; rate: fixed; flag: bool; }
    action f(amount: u256) {
        let elapsed = time - last[caller];
        stake[caller] += elapsed * amount;
    }
}
"#;

    fn type_err(src: &str) -> String {
        compile_luxa(src).expect_err("doveva essere rifiutato").message
    }

    #[test]
    fn mixing_u64_and_u256_is_a_type_error_with_hint() {
        let m = type_err(MIX);
        assert!(m.contains("`u64` e `u256`") && m.contains("u256(x)"), "{m}");
    }

    #[test]
    fn explicit_casts_compile_on_both_targets() {
        let ok = MIX.replace("elapsed * amount", "u256(elapsed) * amount")
            .replace("}\n}\n", "    last[caller] = u64(amount);\n    }\n}\n");
        let r = compile_luxa(&ok).expect("compile");
        assert!(r.cosmwasm_code.contains("lx_to_u256(elapsed)"), "{}", r.cosmwasm_code);
        assert!(r.cosmwasm_code.contains("lx_to_u64(amount)?"), "{}", r.cosmwasm_code);
        assert!(r.solidity_code.contains("uint256(elapsed)"), "{}", r.solidity_code);
        assert!(r.solidity_code.contains("_luxaToU64(amount)"), "{}", r.solidity_code);
    }

    #[test]
    fn type_errors_are_reported_at_lx_level() {
        let t = |body: &str| type_err(&format!(
            "contract T {{ state {{ a: u256; r: fixed; ok: bool; m: map[address]u256; }} \
             action f(p: u256) {{ {body} }} query q() -> u256 {{ return a; }} }}"));
        assert!(t("let n: u256 = 1; n = 2;").contains("mut let"));
        assert!(t("p = 3;").contains("parameter"));
        assert!(t("r = 2;").contains("decimal literal"));
        assert!(t("verify p, \"x\";").contains("must be `bool`"));
        assert!(t("a = caller;").contains("expected `u256`, found `address`"));
        assert!(t("r = r * r;").contains("wrong scale"));
        assert!(t("r *= 2.0;").contains("does not scale correctly"));
        assert!(t("a = -1;").contains("unsigned"));
        assert!(t("if (a) { a = 1; }").contains("`if` condition must be `bool`"));
        assert!(t("if (ok) { let y: u256 = 1; } a = y;").contains("out of scope"));
        assert!(t("let z: foo = 1;").contains("unknown type `foo`"));
        assert!(t("let z: u128 = 1;").contains("u128"));
        assert!(t("a == 1;").contains("expression has no effect"));
        assert!(t("return 5;").contains("only `query`"));
        assert!(t("let w: u256 = 1; let w: u256 = 2;").contains("already declared"));
    }

    #[test]
    fn query_rules_match_what_the_targets_can_compile() {
        let q = |sig: &str| type_err(&format!(
            "contract Q {{ state {{ a: u256; l: list[u256]; }} event E(x: u256) {sig} }}"));
        assert!(q("query g() -> u256 { a = 1; return a; }").contains("queries cannot modify state"));
        assert!(q("query g() -> u256 { emit E(1); return a; }").contains("queries cannot emit"));
        assert!(q("query g() -> u256 { return value; }").contains("not available in queries"));
        assert!(q("query g() -> u256 { if (a > 0) { return a; } }").contains("not all code paths return"));
        assert!(q("query g() { return a; }").contains("must declare a return type"));
        assert!(q("query g(i: u64) -> u256 { return l[i]; }").contains("`list`"));
    }

    #[test]
    fn fixed_arithmetic_accepts_only_correctly_scaled_forms() {
        let src = r#"
contract F {
    constant RATE: fixed = 1.5;
    state { r: fixed; a: u256; }
    init() { r = 2.0; a = 10; }
    action f() {
        a = a * RATE;
        a = a / 1.5;
        r = r * RATE;
        r = r * 3;
        r = r / 2;
        r = r + 0.5;
    }
}"#;
        compile_luxa(src).expect("forme scalabili accettate");
    }

    #[test]
    fn state_defaults_are_applied_in_init() {
        let src = "contract D { state { x: u256 = 5; y: u64 = 7; } action f() { x = x + 1; } }";
        let r = compile_luxa(src).expect("compile");
        assert!(r.solidity_code.contains("x = 5;") && r.solidity_code.contains("y = 7;"), "{}", r.solidity_code);
        assert!(r.cosmwasm_code.contains("X.save"), "{}", r.cosmwasm_code);
        assert!(r.cosmwasm_code.contains("pub fn instantiate"), "{}", r.cosmwasm_code);
        assert!(r.cosmwasm_code.matches("X.save").count() >= 2, "{}", r.cosmwasm_code);
    }

    #[test]
    fn errors_carry_line_and_column() {
        // type error: `a = caller;` sta alla riga 4, colonna 9
        let src = "contract T {\n    state { a: u256; }\n    action f() {\n        a = caller;\n    }\n}\n";
        let e = compile_luxa(src).unwrap_err();
        assert_eq!((e.line, e.column), (4, 9), "{e}");
        assert!(e.to_string().starts_with("luxac error at line 4:9: "), "{e}");

        // errore di nomi (check.rs) dentro un `else if`: riga 6, colonna 13
        let src = "contract T {\n    state { a: u256; }\n    action f() {\n        if (a > 1) { a = 1; }\n        else if (a > 2) {\n            a = colar;\n        }\n    }\n}\n";
        let e = compile_luxa(src).unwrap_err();
        assert_eq!((e.line, e.column), (6, 13), "{e}");
        assert!(e.message.contains("colar"), "{e}");

        // errore di sintassi: manca il `;`
        let src = "contract T {\n    state { a: u256; }\n    action f() {\n        a = 1\n    }\n}\n";
        let e = compile_luxa(src).unwrap_err();
        assert_eq!(e.line, 5, "{e}");
        assert!(e.column > 0, "{e}");
    }

    fn pos(src: &str) -> (usize, usize) {
        let e = compile_luxa(src).expect_err("doveva essere rifiutato");
        (e.line, e.column)
    }

    #[test]
    fn syntax_errors_are_readable_english() {
        let msg = |src: &str| compile_luxa(src).unwrap_err().message;
        let cases = [
            ("contract T { state { a: u256; } action f() { a = 1 } }", "expected `;`, found `}`"),
            ("contract T { foo }", "unexpected `foo` in contract body; expected `state`"),
            ("contract T { state { a: u256; } action f() { a = ; } }", "expected an expression, found `;`"),
            ("contract T { state { a: u256; } } x", "unexpected `x` after the end of the contract"),
            ("contract T {", "missing `}` to close the contract"),
            ("contract T { state { : u256; } }", "expected an identifier, found `:`"),
            ("version = x; contract T { }", "expected a version number such as `1.0`, found `x`"),
            ("contract T { state { a: u256; } action f() { verify a, \"x\" \"y\"; } }", "expected `;`, found a string literal"),
            ("contract T { state { a: u256; } query g() -> (u256,) { return a; } }", "a tuple type needs at least 2 elements"),
            ("contract T { state { a: u256; } query g() -> (u256, u256) { return (a,); } }", "a tuple needs at least 2 elements"),
            ("mod T { }", "expected `contract`, found `mod`"),
        ];
        for (src, want) in cases {
            let m = msg(src);
            assert!(m.contains(want), "{src}\n  atteso: {want}\n  trovato: {m}");
            // niente formato Debug di Rust nei messaggi
            assert!(!m.contains("Symbol(") && !m.contains("Ident(") && !m.contains("Number("), "{m}");
        }
    }

    #[test]
    fn declaration_errors_have_positions() {
        // tipo di stato sconosciuto: nome `a` alla riga 2, colonna 13
        assert_eq!(pos("contract T {\n    state { a: foo; }\n}\n"), (2, 13));
        // costante non letterale: nome `K` alla riga 2, colonna 14
        assert_eq!(pos("contract T {\n    constant K: u256 = 1 + 2;\n}\n"), (2, 14));
        // campo di evento che inizia con `_`: riga 3, colonna 13
        assert_eq!(pos("contract T {\n    state { a: u256; }\n    event E(_x: u256)\n}\n"), (3, 13));
        // tipo di parametro sconosciuto: `p` alla riga 3, colonna 14
        assert_eq!(pos("contract T {\n    state { a: u256; }\n    action f(p: foo) { a = 1; }\n}\n"), (3, 14));
        // `use` di un modulo che non esiste: riga 1, colonna 1
        assert_eq!(pos("use luxa::nope;\ncontract T { state { a: u256; } }\n"), (1, 1));
        // errore dichiarato due volte: seconda dichiarazione, riga 4, colonna 11
        assert_eq!(
            pos("contract T {\n    state { a: u256; }\n    error Boom();\n    error Boom();\n}\n"),
            (4, 11)
        );
    }

    #[test]
    fn diagnose_reports_every_problem_with_positions() {
        let src = "contract T {\n    state { a: u256; r: fixed; }\n    action f() {\n        a = caller;\n        r = 2;\n        verify a, \"x\";\n    }\n}\n";
        let d = diagnose(src);
        let at: Vec<(usize, usize)> = d.iter().map(|x| (x.line, x.column)).collect();
        assert_eq!(at, vec![(4, 9), (5, 9), (6, 9)], "{d:?}");
        assert!(d.iter().all(|x| x.severity == "error" && !x.message.starts_with(char::is_numeric)));
        assert!(diagnose(VAULT).is_empty());
        // errore di sintassi: un solo problema, con posizione
        let p = diagnose("contract T {\n    state { a: u256; }\n    action f() { a = 1 }\n}\n");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].line, 3);
    }

    #[test]
    fn ast_json_keeps_statement_keys_and_adds_position() {
        let r = compile_luxa(VAULT).expect("compile");
        let v: serde_json::Value = serde_json::from_str(&r.ast_json).expect("json");
        let stmt = &v["contract"]["actions"][0]["body"][0];
        assert!(stmt.get("Verify").is_some(), "{stmt}");
        assert!(stmt["line"].as_u64().unwrap() > 0 && stmt["col"].as_u64().unwrap() > 0, "{stmt}");
    }

    #[test]
    fn unknown_identifier_is_rejected() {
        let bad = VAULT.replace("owner = caller;", "owner = colar;");
        let e = compile_luxa(&bad).unwrap_err();
        assert!(e.message.contains("colar"), "{}", e.message);
    }
}