//! Recursive-descent parser for LX.
//!
//! Consumes the flat `Token` stream from the lexer and produces the AST
//! defined in `ast.rs`. Keywords (`contract`, `state`, `action`, `verify`,
//! ...) are recognised here by matching identifier text — the lexer never
//! sees them as anything but plain identifiers.

use crate::ast::*;
use crate::lexer::{TokKind, Token};

/// Descrizione leggibile di un token per i messaggi d'errore (niente formato `Debug` di Rust).
fn describe(kind: &TokKind) -> String {
    match kind {
        TokKind::Eof => "end of file".to_string(),
        TokKind::Str(_) => "a string literal".to_string(),
        TokKind::Number(n) => format!("number `{n}`"),
        TokKind::Ident(s) | TokKind::Symbol(s) => format!("`{s}`"),
    }
}

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

#[derive(Debug)]
pub struct ParseError {
    pub message: String,
    pub line: usize,
    pub col: usize,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}:{}: {}", self.line, self.col, self.message)
    }
}

type PResult<T> = Result<T, ParseError>;

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Parser { tokens, pos: 0 }
    }

    // ---- low-level helpers -------------------------------------------------

    fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn peek_kind(&self) -> &TokKind {
        &self.peek().kind
    }

    fn line(&self) -> usize {
        self.peek().line
    }

    fn col(&self) -> usize {
        self.peek().col
    }

    fn advance(&mut self) -> Token {
        let tok = self.tokens[self.pos].clone();
        if !matches!(tok.kind, TokKind::Eof) {
            self.pos += 1;
        }
        tok
    }

    fn err<T>(&self, msg: impl Into<String>) -> PResult<T> {
        Err(ParseError { message: msg.into(), line: self.line(), col: self.col() })
    }

    /// True if the current token is the identifier `word`.
    fn is_ident(&self, word: &str) -> bool {
        matches!(self.peek_kind(), TokKind::Ident(s) if s == word)
    }

    /// True if the current token is the symbol `sym`.
    fn is_symbol(&self, sym: &str) -> bool {
        matches!(self.peek_kind(), TokKind::Symbol(s) if s == sym)
    }

    /// Consume the current token if it is the identifier `word`; error otherwise.
    fn expect_ident(&mut self, word: &str) -> PResult<()> {
        if self.is_ident(word) {
            self.advance();
            Ok(())
        } else {
            self.err(format!("expected `{}`, found {}", word, describe(self.peek_kind())))
        }
    }

    /// Consume the current token if it is the symbol `sym`; error otherwise.
    fn expect_symbol(&mut self, sym: &str) -> PResult<()> {
        if self.is_symbol(sym) {
            self.advance();
            Ok(())
        } else {
            self.err(format!("expected `{}`, found {}", sym, describe(self.peek_kind())))
        }
    }

    /// Consume and return an identifier's text (any identifier, not a fixed keyword).
    fn expect_any_ident(&mut self) -> PResult<String> {
        match self.peek_kind().clone() {
            TokKind::Ident(s) => {
                self.advance();
                Ok(s)
            }
            other => self.err(format!("expected an identifier, found {}", describe(&other))),
        }
    }

    // ---- top level -----------------------------------------------------------

    pub fn parse_program(&mut self) -> PResult<Program> {
        let mut version = None;
        let mut uses = Vec::new();
        let mut use_pos = Vec::new();

        // `version = ...;` and any number of `use path;` declarations may
        // appear in either order (and interleaved) before `contract`.
        loop {
            if self.is_ident("version") {
                self.advance();
                self.expect_symbol("=")?;
                // version number is lexed as a Number token, e.g. "1.0"
                match self.peek_kind().clone() {
                    TokKind::Number(n) => {
                        self.advance();
                        version = Some(n);
                    }
                    other => {
                        return self.err(format!(
                            "expected a version number such as `1.0`, found {}",
                            describe(&other)
                        ))
                    }
                }
                self.expect_symbol(";")?;
            } else if self.is_ident("use") {
                use_pos.push((self.line(), self.col()));
                uses.push(self.parse_use()?);
            } else {
                break;
            }
        }

        self.expect_ident("contract")?;
        let contract = self.parse_contract()?;

        if !matches!(self.peek_kind(), TokKind::Eof) {
            return self.err(format!(
                "unexpected {} after the end of the contract",
                describe(self.peek_kind())
            ));
        }

        Ok(Program { version, uses, use_pos, contract })
    }

    /// `use luxa::math;` — a leading import. LX has no aliasing (`as`) or
    /// braced multi-imports today; each `use` names exactly one path.
    fn parse_use(&mut self) -> PResult<Vec<String>> {
        self.expect_ident("use")?;
        let path = self.parse_path_segments()?;
        self.expect_symbol(";")?;
        Ok(path)
    }

    /// One or more identifiers joined by `::`, e.g. `luxa::math::sqrt`.
    fn parse_path_segments(&mut self) -> PResult<Vec<String>> {
        let mut segments = vec![self.expect_any_ident()?];
        while self.is_symbol("::") {
            self.advance();
            segments.push(self.expect_any_ident()?);
        }
        Ok(segments)
    }

    fn parse_contract(&mut self) -> PResult<Contract> {
        let name = self.expect_any_ident()?;
        self.expect_symbol("{")?;

        let mut state_vars = Vec::new();
        let mut constants = Vec::new();
        let mut events = Vec::new();
        let mut errors = Vec::new();
        let mut init = None;
        let mut actions = Vec::new();
        let mut queries = Vec::new();

        while !self.is_symbol("}") {
            if self.is_ident("state") {
                self.parse_state_item(&mut state_vars)?;
            } else if self.is_ident("constant") {
                constants.push(self.parse_constant()?);
            } else if self.is_ident("event") {
                events.push(self.parse_event()?);
            } else if self.is_ident("error") {
                errors.push(self.parse_error_def()?);
            } else if self.is_ident("init") {
                let f = self.parse_function(FnKind::Init)?;
                init = Some(f);
            } else if self.is_ident("action") {
                actions.push(self.parse_function(FnKind::Action)?);
            } else if self.is_ident("query") {
                queries.push(self.parse_function(FnKind::Query)?);
            } else if matches!(self.peek_kind(), TokKind::Eof) {
                return self.err("unexpected end of file: missing `}` to close the contract");
            } else {
                return self.err(format!(
                    "unexpected {} in contract body; expected `state`, `constant`, `event`, `error`, `init`, `action` or `query`",
                    describe(self.peek_kind())
                ));
            }
        }
        self.expect_symbol("}")?;

        Ok(Contract { name, state_vars, constants, events, errors, init, actions, queries })
    }

    /// Handles both forms:
    ///   state { field: Type; field2: Type; }
    ///   state field: Type = expr;
    fn parse_state_item(&mut self, out: &mut Vec<StateVar>) -> PResult<()> {
        self.expect_ident("state")?;
        if self.is_symbol("{") {
            self.advance();
            while !self.is_symbol("}") {
                let (line, col) = (self.line(), self.col());
                let name = self.expect_any_ident()?;
                self.expect_symbol(":")?;
                let ty = self.parse_type()?;
                let default = if self.is_symbol("=") {
                    self.advance();
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                self.expect_symbol(";")?;
                out.push(StateVar { line, col, name, ty, default });
            }
            self.expect_symbol("}")?;
        } else {
            let (line, col) = (self.line(), self.col());
            let name = self.expect_any_ident()?;
            self.expect_symbol(":")?;
            let ty = self.parse_type()?;
            let default = if self.is_symbol("=") {
                self.advance();
                Some(self.parse_expr()?)
            } else {
                None
            };
            self.expect_symbol(";")?;
            out.push(StateVar { line, col, name, ty, default });
        }
        Ok(())
    }

    fn parse_constant(&mut self) -> PResult<Constant> {
        self.expect_ident("constant")?;
        let (line, col) = (self.line(), self.col());
        let name = self.expect_any_ident()?;
        self.expect_symbol(":")?;
        let ty = self.parse_type()?;
        self.expect_symbol("=")?;
        let value = self.parse_expr()?;
        self.expect_symbol(";")?;
        Ok(Constant { line, col, name, ty, value })
    }

    fn parse_event(&mut self) -> PResult<EventDef> {
        self.expect_ident("event")?;
        let (line, col) = (self.line(), self.col());
        let name = self.expect_any_ident()?;
        self.expect_symbol("(")?;
        let fields = self.parse_param_list()?;
        self.expect_symbol(")")?;
        // Trailing ';' is optional: the spec examples omit it after events.
        if self.is_symbol(";") {
            self.advance();
        }
        Ok(EventDef { line, col, name, fields })
    }

    /// `error Name(field: Type, ...);` — il `;` finale e' opzionale, come per gli eventi.
    fn parse_error_def(&mut self) -> PResult<ErrorDef> {
        self.expect_ident("error")?;
        let (line, col) = (self.line(), self.col());
        let name = self.expect_any_ident()?;
        self.expect_symbol("(")?;
        let fields = self.parse_param_list()?;
        self.expect_symbol(")")?;
        if self.is_symbol(";") {
            self.advance();
        }
        Ok(ErrorDef { line, col, name, fields })
    }

    fn parse_param_list(&mut self) -> PResult<Vec<Param>> {
        let mut params = Vec::new();
        if self.is_symbol(")") {
            return Ok(params);
        }
        loop {
            let (line, col) = (self.line(), self.col());
            let name = self.expect_any_ident()?;
            self.expect_symbol(":")?;
            let ty = self.parse_type()?;
            params.push(Param { line, col, name, ty });
            if self.is_symbol(",") {
                self.advance();
                continue;
            }
            break;
        }
        Ok(params)
    }

    /// Parses `u256`, `address`, `map[K]V`, `list[T]`, `(T1, T2, ...)`, or any
    /// other named type.
    fn parse_type(&mut self) -> PResult<Type> {
        if self.is_symbol("(") {
            self.advance();
            let mut items = vec![self.parse_type()?];
            while self.is_symbol(",") {
                self.advance();
                if self.is_symbol(")") {
                    break; // virgola finale ammessa
                }
                items.push(self.parse_type()?);
            }
            if items.len() < 2 {
                return self.err("a tuple type needs at least 2 elements (for a single type, write `T` without parentheses)");
            }
            self.expect_symbol(")")?;
            return Ok(Type::Tuple(items));
        }
        let name = self.expect_any_ident()?;
        match name.as_str() {
            "map" => {
                self.expect_symbol("[")?;
                let key = self.parse_type()?;
                self.expect_symbol("]")?;
                let value = self.parse_type()?;
                Ok(Type::Map(Box::new(key), Box::new(value)))
            }
            "list" => {
                self.expect_symbol("[")?;
                let elem = self.parse_type()?;
                self.expect_symbol("]")?;
                Ok(Type::List(Box::new(elem)))
            }
            other => Ok(Type::Simple(other.to_string())),
        }
    }

    fn parse_function(&mut self, kind: FnKind) -> PResult<Function> {
        let keyword = match kind {
            FnKind::Init => "init",
            FnKind::Action => "action",
            FnKind::Query => "query",
        };
        let (line, col) = (self.line(), self.col());
        self.expect_ident(keyword)?;

        let name = if kind == FnKind::Init {
            "init".to_string()
        } else {
            self.expect_any_ident()?
        };

        self.expect_symbol("(")?;
        let params = self.parse_param_list()?;
        self.expect_symbol(")")?;

        let ret_type = if self.is_symbol("->") {
            self.advance();
            Some(self.parse_type()?)
        } else {
            None
        };

        let body = self.parse_block()?;

        Ok(Function { line, col, kind, name, params, ret_type, body })
    }

    // ---- statements -----------------------------------------------------------

    fn parse_block(&mut self) -> PResult<Vec<Stmt>> {
        self.expect_symbol("{")?;
        let mut stmts = Vec::new();
        while !self.is_symbol("}") {
            stmts.push(self.parse_stmt()?);
        }
        self.expect_symbol("}")?;
        Ok(stmts)
    }

    /// Un'istruzione con la posizione del suo primo token.
    fn parse_stmt(&mut self) -> PResult<Stmt> {
        let (line, col) = (self.line(), self.col());
        let kind = self.parse_stmt_kind()?;
        Ok(Stmt { kind, line, col })
    }

    fn parse_stmt_kind(&mut self) -> PResult<StmtKind> {
        if self.is_ident("let") || self.is_ident("mut") {
            return self.parse_let();
        }
        if self.is_ident("verify") {
            return self.parse_verify();
        }
        if self.is_ident("emit") {
            return self.parse_emit();
        }
        if self.is_ident("return") {
            return self.parse_return();
        }
        if self.is_ident("if") {
            return self.parse_if();
        }
        self.parse_assign_or_expr_stmt()
    }

    fn parse_let(&mut self) -> PResult<StmtKind> {
        let mutable = if self.is_ident("mut") {
            self.advance();
            self.expect_ident("let")?;
            true
        } else {
            self.expect_ident("let")?;
            false
        };
        let name = self.expect_any_ident()?;
        let ty = if self.is_symbol(":") {
            self.advance();
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect_symbol("=")?;
        let value = self.parse_expr()?;
        self.expect_symbol(";")?;
        Ok(StmtKind::Let { name, ty, mutable, value })
    }

    fn parse_verify(&mut self) -> PResult<StmtKind> {
        self.expect_ident("verify")?;
        let cond = self.parse_expr()?;
        self.expect_symbol(",")?;
        let message = self.parse_expr()?;
        self.expect_symbol(";")?;
        Ok(StmtKind::Verify { cond, message })
    }

    fn parse_emit(&mut self) -> PResult<StmtKind> {
        self.expect_ident("emit")?;
        let name = self.expect_any_ident()?;
        self.expect_symbol("(")?;
        let mut args = Vec::new();
        if !self.is_symbol(")") {
            loop {
                args.push(self.parse_expr()?);
                if self.is_symbol(",") {
                    self.advance();
                    continue;
                }
                break;
            }
        }
        self.expect_symbol(")")?;
        self.expect_symbol(";")?;
        Ok(StmtKind::Emit { name, args })
    }

    fn parse_return(&mut self) -> PResult<StmtKind> {
        self.expect_ident("return")?;
        if self.is_symbol(";") {
            self.advance();
            return Ok(StmtKind::Return(None));
        }
        let value = self.parse_expr()?;
        self.expect_symbol(";")?;
        Ok(StmtKind::Return(Some(value)))
    }

    fn parse_if(&mut self) -> PResult<StmtKind> {
        self.expect_ident("if")?;
        self.expect_symbol("(")?;
        let cond = self.parse_expr()?;
        self.expect_symbol(")")?;
        let then_branch = self.parse_block()?;
        let else_branch = if self.is_ident("else") {
            self.advance();
            if self.is_ident("if") {
                // `else if (...) {...}` == `else { if (...) {...} }`
                Some(vec![self.parse_stmt()?])
            } else {
                Some(self.parse_block()?)
            }
        } else {
            None
        };
        Ok(StmtKind::If { cond, then_branch, else_branch })
    }

    /// Anything that isn't one of the statement keywords: either an
    /// assignment (`x = e;`, `x += e;`, ...) or a bare expression statement
    /// (e.g. a call used for its side effects).
    fn parse_assign_or_expr_stmt(&mut self) -> PResult<StmtKind> {
        let expr = self.parse_expr()?;
        const ASSIGN_OPS: &[&str] = &["=", "+=", "-=", "*=", "/="];
        if let TokKind::Symbol(s) = self.peek_kind().clone() {
            if ASSIGN_OPS.contains(&s.as_str()) {
                self.advance();
                let value = self.parse_expr()?;
                self.expect_symbol(";")?;
                return Ok(StmtKind::Assign { target: expr, op: s, value });
            }
        }
        self.expect_symbol(";")?;
        Ok(StmtKind::ExprStmt(expr))
    }

    // ---- expressions (precedence climbing) -------------------------------------

    fn parse_expr(&mut self) -> PResult<Expr> {
        self.parse_or()
    }

    /// `a || b` (priorita' piu' bassa).
    fn parse_or(&mut self) -> PResult<Expr> {
        let mut left = self.parse_and()?;
        while self.is_symbol("||") {
            self.advance();
            let right = self.parse_and()?;
            left = Expr::Binary(Box::new(left), "||".to_string(), Box::new(right));
        }
        Ok(left)
    }

    /// `a && b` (lega piu' forte di `||`, piu' debole dell'uguaglianza).
    fn parse_and(&mut self) -> PResult<Expr> {
        let mut left = self.parse_equality()?;
        while self.is_symbol("&&") {
            self.advance();
            let right = self.parse_equality()?;
            left = Expr::Binary(Box::new(left), "&&".to_string(), Box::new(right));
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> PResult<Expr> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = match self.peek_kind() {
                TokKind::Symbol(s) if s == "==" || s == "!=" => s.clone(),
                _ => break,
            };
            self.advance();
            let right = self.parse_comparison()?;
            left = Expr::Binary(Box::new(left), op, Box::new(right));
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> PResult<Expr> {
        let mut left = self.parse_additive()?;
        loop {
            let op = match self.peek_kind() {
                TokKind::Symbol(s) if s == "<" || s == ">" || s == "<=" || s == ">=" => s.clone(),
                _ => break,
            };
            self.advance();
            let right = self.parse_additive()?;
            left = Expr::Binary(Box::new(left), op, Box::new(right));
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> PResult<Expr> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let op = match self.peek_kind() {
                TokKind::Symbol(s) if s == "+" || s == "-" => s.clone(),
                _ => break,
            };
            self.advance();
            let right = self.parse_multiplicative()?;
            left = Expr::Binary(Box::new(left), op, Box::new(right));
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> PResult<Expr> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek_kind() {
                TokKind::Symbol(s) if s == "*" || s == "/" || s == "%" => s.clone(),
                _ => break,
            };
            self.advance();
            let right = self.parse_unary()?;
            left = Expr::Binary(Box::new(left), op, Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> PResult<Expr> {
        if let TokKind::Symbol(s) = self.peek_kind().clone() {
            if s == "!" || s == "-" {
                self.advance();
                let operand = self.parse_unary()?;
                return Ok(Expr::Unary(s, Box::new(operand)));
            }
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> PResult<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.is_symbol(".") {
                self.advance();
                let field = self.expect_any_ident()?;
                expr = Expr::Field(Box::new(expr), field);
            } else if self.is_symbol("(") {
                self.advance();
                let mut args = Vec::new();
                if !self.is_symbol(")") {
                    loop {
                        args.push(self.parse_expr()?);
                        if self.is_symbol(",") {
                            self.advance();
                            continue;
                        }
                        break;
                    }
                }
                self.expect_symbol(")")?;
                expr = Expr::Call(Box::new(expr), args);
            } else if self.is_symbol("[") {
                self.advance();
                let index = self.parse_expr()?;
                self.expect_symbol("]")?;
                expr = Expr::Index(Box::new(expr), Box::new(index));
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> PResult<Expr> {
        match self.peek_kind().clone() {
            TokKind::Number(n) => {
                self.advance();
                if n.contains('.') {
                    Ok(Expr::FloatLit(n))
                } else {
                    Ok(Expr::IntLit(n))
                }
            }
            TokKind::Str(s) => {
                self.advance();
                Ok(Expr::StrLit(s))
            }
            TokKind::Ident(s) if s == "true" => {
                self.advance();
                Ok(Expr::BoolLit(true))
            }
            TokKind::Ident(s) if s == "false" => {
                self.advance();
                Ok(Expr::BoolLit(false))
            }
            TokKind::Ident(s) => {
                self.advance();
                if self.is_symbol("::") {
                    let mut segments = vec![s];
                    while self.is_symbol("::") {
                        self.advance();
                        segments.push(self.expect_any_ident()?);
                    }
                    Ok(Expr::Path(segments))
                } else {
                    Ok(Expr::Ident(s))
                }
            }
            TokKind::Symbol(s) if s == "(" => {
                self.advance();
                let first = self.parse_expr()?;
                if !self.is_symbol(",") {
                    self.expect_symbol(")")?;
                    return Ok(Expr::Grouping(Box::new(first)));
                }
                // `(a, b, ...)` — tupla
                let mut items = vec![first];
                while self.is_symbol(",") {
                    self.advance();
                    if self.is_symbol(")") {
                        break; // virgola finale ammessa
                    }
                    items.push(self.parse_expr()?);
                }
                if items.len() < 2 {
                    return self.err("a tuple needs at least 2 elements");
                }
                self.expect_symbol(")")?;
                Ok(Expr::Tuple(items))
            }
            other => self.err(format!("expected an expression, found {}", describe(&other))),
        }
    }
}

/// Convenience entry point: source text in, `Program` AST out.
pub fn parse_source(src: &str) -> PResult<Program> {
    let tokens = crate::lexer::Lexer::new(src).tokenize();
    let mut parser = Parser::new(tokens);
    parser.parse_program()
}