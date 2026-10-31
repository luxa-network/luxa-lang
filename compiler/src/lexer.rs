//! Lexer for LX (.lx).
//!
//! Turns raw source text into a flat stream of `Token`s. Keywords are NOT
//! resolved here — the lexer only ever produces `Ident`; the parser decides
//! whether an identifier like `contract` or `verify` is a keyword based on
//! context. This keeps the lexer small and keeps keyword lists in one place
//! (the parser).

#[derive(Debug, Clone, PartialEq)]
pub enum TokKind {
    Ident(String),
    Number(String),
    Str(String),
    /// Punctuation / operators, e.g. "{", "->", "==", "+=".
    Symbol(String),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokKind,
    pub line: usize,
    /// Colonna 1-based (in byte) dell'inizio del token.
    pub col: usize,
}

pub struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    line: usize,
    /// Offset del primo byte della riga corrente (per calcolare la colonna).
    line_start: usize,
}

/// Multi-character symbols, checked longest-first.
const MULTI_SYMBOLS: &[&str] = &[
    "->", "==", "!=", ">=", "<=", "+=", "-=", "*=", "/=", "::", "&&", "||",
];

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Lexer { src: src.as_bytes(), pos: 0, line: 1, line_start: 0 }
    }

    fn peek_char(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.src.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let c = self.peek_char();
        if let Some(b'\n') = c {
            self.line += 1;
            self.line_start = self.pos + 1;
        }
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn skip_whitespace_and_comments(&mut self) {
        loop {
            match self.peek_char() {
                Some(c) if c == b' ' || c == b'\t' || c == b'\r' || c == b'\n' => {
                    self.bump();
                }
                Some(b'/') if self.peek_at(1) == Some(b'/') => {
                    while let Some(c) = self.peek_char() {
                        if c == b'\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => {
                    self.bump();
                    self.bump();
                    loop {
                        match self.peek_char() {
                            None => break,
                            Some(b'*') if self.peek_at(1) == Some(b'/') => {
                                self.bump();
                                self.bump();
                                break;
                            }
                            _ => {
                                self.bump();
                            }
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn lex_ident(&mut self) -> String {
        let start = self.pos;
        while let Some(c) = self.peek_char() {
            if c.is_ascii_alphanumeric() || c == b'_' {
                self.bump();
            } else {
                break;
            }
        }
        String::from_utf8_lossy(&self.src[start..self.pos]).into_owned()
    }

    fn lex_number(&mut self) -> String {
        let start = self.pos;
        while let Some(c) = self.peek_char() {
            if c.is_ascii_digit() {
                self.bump();
            } else {
                break;
            }
        }
        // Optional fractional part: only consume the '.' if followed by a digit,
        // so `amount.transfer()` isn't mis-lexed as a number.
        if self.peek_char() == Some(b'.') {
            if let Some(d) = self.peek_at(1) {
                if d.is_ascii_digit() {
                    self.bump();
                    while let Some(c) = self.peek_char() {
                        if c.is_ascii_digit() {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                }
            }
        }
        String::from_utf8_lossy(&self.src[start..self.pos]).into_owned()
    }

    fn lex_string(&mut self) -> String {
        self.bump(); // opening quote
        // Si accumulano BYTE e si decodifica una volta sola alla fine: spingere
        // `byte as char` corrompeva ogni carattere UTF-8 multibyte (arabo, accenti...).
        let mut buf: Vec<u8> = Vec::new();
        loop {
            match self.bump() {
                None => break, // unterminated string; caller sees what we got
                Some(b'"') => break,
                Some(b'\\') => {
                    // Minimal escape handling: \" \\ \n \t
                    match self.bump() {
                        Some(b'n') => buf.push(b'\n'),
                        Some(b't') => buf.push(b'\t'),
                        Some(b'"') => buf.push(b'"'),
                        Some(b'\\') => buf.push(b'\\'),
                        Some(c) => buf.push(c),
                        None => break,
                    }
                }
                Some(c) => buf.push(c),
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    pub fn tokenize(mut self) -> Vec<Token> {
        let mut tokens = Vec::new();
        loop {
            self.skip_whitespace_and_comments();
            let line = self.line;
            let col = self.pos - self.line_start + 1;
            let c = match self.peek_char() {
                None => {
                    tokens.push(Token { kind: TokKind::Eof, line, col });
                    break;
                }
                Some(c) => c,
            };

            if c.is_ascii_alphabetic() || c == b'_' {
                let text = self.lex_ident();
                tokens.push(Token { kind: TokKind::Ident(text), line, col });
                continue;
            }

            if c.is_ascii_digit() {
                let text = self.lex_number();
                tokens.push(Token { kind: TokKind::Number(text), line, col });
                continue;
            }

            if c == b'"' {
                let text = self.lex_string();
                tokens.push(Token { kind: TokKind::Str(text), line, col });
                continue;
            }

            // Try multi-char symbols first.
            let rest = &self.src[self.pos..];
            let mut matched: Option<&str> = None;
            for sym in MULTI_SYMBOLS {
                let bytes = sym.as_bytes();
                if rest.len() >= bytes.len() && &rest[..bytes.len()] == bytes {
                    matched = Some(sym);
                    break;
                }
            }
            if let Some(sym) = matched {
                for _ in 0..sym.len() {
                    self.bump();
                }
                tokens.push(Token { kind: TokKind::Symbol(sym.to_string()), line, col });
                continue;
            }

            // Single-char symbol (covers { } ( ) [ ] , ; : . + - * / = < > !).
            self.bump();
            tokens.push(Token {
                kind: TokKind::Symbol((c as char).to_string()),
                line,
                col,
            });
        }
        tokens
    }
}