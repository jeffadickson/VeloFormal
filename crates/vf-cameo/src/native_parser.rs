use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;
use vf_dsl::ast::{
    BinOp, ClockDecl, Contract, EdgeKind, EnsureClause, EnsureTiming, Expr, ExprKind, GhostDecl,
    LabeledExpr, LeanProofBinding, Operation, ParamDecl, ResetDecl, SecureClause, SymbolicDecl,
    SymbolicKind, UnOp, UpdateBlock, UpdateStmt, UseClause, XFreeClause,
};
use vf_dsl::lexer::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    At,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Semi,
    Dot,
    DotDot,
    Question,
    Arrow,      // =>
    EqEq,       // ==
    BangEq,     // !=
    Le,         // <=
    Ge,         // >=
    Lt,         // <
    Gt,         // >
    Shl,        // <<
    Shr,        // >>
    Ashr,       // >>>
    LogAnd,     // &&
    LogOr,      // ||
    BitAnd,     // &
    BitOr,      // |
    BitXor,     // ^
    BitNot,     // ~
    Bang,       // !
    Plus,       // +
    Minus,      // -
    Star,       // *
    Slash,      // /
    Percent,    // %
    Eq,         // =
    Ident(String),
    Str(String),
    Int(u64),
    SizedLit { width: u32, signed: bool, bits: String },
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Tok,
    span: Span,
}

fn lex(src: &str) -> Result<Vec<Token>> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut toks = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            col += 1;
            continue;
        }
        if b == b'\n' {
            i += 1;
            line += 1;
            col = 1;
            continue;
        }
        // Line comments: `//` or `--`
        if (b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/')
            || (b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-')
        {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comments `/* ... */`
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            col += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }

        let span = Span { line, col };

        // String literal
        if b == b'"' {
            i += 1;
            col += 1;
            let mut s = String::new();
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                    col += 1;
                    match bytes[i] {
                        b'n' => s.push('\n'),
                        b't' => s.push('\t'),
                        b'"' => s.push('"'),
                        b'\\' => s.push('\\'),
                        other => s.push(other as char),
                    }
                } else {
                    s.push(bytes[i] as char);
                }
                i += 1;
                col += 1;
            }
            if i >= bytes.len() {
                bail!("unterminated string literal at {span}");
            }
            i += 1;
            col += 1;
            toks.push(Token {
                kind: Tok::Str(s),
                span,
            });
            continue;
        }

        // Numbers (including 0x..., 0b..., and Verilog sized literals like 4'b1010, 8'hFF)
        if b.is_ascii_digit() {
            let start = i;
            if b == b'0' && i + 1 < bytes.len() && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
                i += 2;
                col += 2;
                let hstart = i;
                while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                    col += 1;
                }
                let cleaned: String = src[hstart..i].chars().filter(|&c| c != '_').collect();
                let v = u64::from_str_radix(&cleaned, 16)?;
                toks.push(Token {
                    kind: Tok::Int(v),
                    span,
                });
                continue;
            }
            if b == b'0' && i + 1 < bytes.len() && (bytes[i + 1] == b'b' || bytes[i + 1] == b'B') {
                i += 2;
                col += 2;
                let bstart = i;
                while i < bytes.len() && (bytes[i] == b'0' || bytes[i] == b'1' || bytes[i] == b'_') {
                    i += 1;
                    col += 1;
                }
                let cleaned: String = src[bstart..i].chars().filter(|&c| c != '_').collect();
                let v = u64::from_str_radix(&cleaned, 2)?;
                toks.push(Token {
                    kind: Tok::Int(v),
                    span,
                });
                continue;
            }
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
                col += 1;
            }
            let num_str: String = src[start..i].chars().filter(|&c| c != '_').collect();
            if i < bytes.len() && bytes[i] == b'\'' {
                let width: u32 = num_str.parse()?;
                i += 1;
                col += 1;
                let mut signed = false;
                if i < bytes.len() && (bytes[i] == b's' || bytes[i] == b'S') {
                    signed = true;
                    i += 1;
                    col += 1;
                }
                let radix_ch = if i < bytes.len() { bytes[i] } else { b'd' };
                i += 1;
                col += 1;
                let dstart = i;
                while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                    col += 1;
                }
                let digits: String = src[dstart..i].chars().filter(|&c| c != '_').collect();
                let val = match radix_ch {
                    b'b' | b'B' => u128::from_str_radix(&digits, 2)?,
                    b'h' | b'H' => u128::from_str_radix(&digits, 16)?,
                    b'd' | b'D' => digits.parse::<u128>()?,
                    other => bail!("unsupported sized literal radix '{}' at {span}", other as char),
                };
                let mut bits = String::with_capacity(width as usize);
                for bit_i in (0..width).rev() {
                    bits.push(if bit_i < 128 && ((val >> bit_i) & 1) != 0 {
                        '1'
                    } else {
                        '0'
                    });
                }
                toks.push(Token {
                    kind: Tok::SizedLit {
                        width,
                        signed,
                        bits,
                    },
                    span,
                });
                continue;
            }
            let v: u64 = num_str.parse()?;
            toks.push(Token {
                kind: Tok::Int(v),
                span,
            });
            continue;
        }

        // Identifiers
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
                col += 1;
            }
            let ident = src[start..i].to_string();
            toks.push(Token {
                kind: Tok::Ident(ident),
                span,
            });
            continue;
        }

        // Multi-char operators
        let rem = &src[i..];
        let matched = if rem.starts_with(">>>") {
            Some((Tok::Ashr, 3))
        } else if rem.starts_with("=>") {
            Some((Tok::Arrow, 2))
        } else if rem.starts_with("==") {
            Some((Tok::EqEq, 2))
        } else if rem.starts_with("!=") {
            Some((Tok::BangEq, 2))
        } else if rem.starts_with("<=") {
            Some((Tok::Le, 2))
        } else if rem.starts_with(">=") {
            Some((Tok::Ge, 2))
        } else if rem.starts_with("<<") {
            Some((Tok::Shl, 2))
        } else if rem.starts_with(">>") {
            Some((Tok::Shr, 2))
        } else if rem.starts_with("&&") {
            Some((Tok::LogAnd, 2))
        } else if rem.starts_with("||") {
            Some((Tok::LogOr, 2))
        } else if rem.starts_with("..") {
            Some((Tok::DotDot, 2))
        } else {
            None
        };
        if let Some((kind, len)) = matched {
            toks.push(Token { kind, span });
            i += len;
            col += len;
            continue;
        }

        let single = match b {
            b'@' => Tok::At,
            b'(' => Tok::LParen,
            b')' => Tok::RParen,
            b'{' => Tok::LBrace,
            b'}' => Tok::RBrace,
            b'[' => Tok::LBracket,
            b']' => Tok::RBracket,
            b',' => Tok::Comma,
            b':' => Tok::Colon,
            b';' => Tok::Semi,
            b'?' => Tok::Question,
            b'<' => Tok::Lt,
            b'>' => Tok::Gt,
            b'&' => Tok::BitAnd,
            b'|' => Tok::BitOr,
            b'^' => Tok::BitXor,
            b'~' => Tok::BitNot,
            b'!' => Tok::Bang,
            b'+' => Tok::Plus,
            b'-' => Tok::Minus,
            b'*' => Tok::Star,
            b'/' => Tok::Slash,
            b'%' => Tok::Percent,
            b'.' => Tok::Dot,
            b'=' => Tok::Eq,
            other => bail!("unexpected character '{}' in .cameo at {span}", other as char),
        };
        toks.push(Token { kind: single, span });
        i += 1;
        col += 1;
    }

    toks.push(Token {
        kind: Tok::Eof,
        span: Span { line, col },
    });
    Ok(toks)
}

#[derive(Debug, Clone)]
pub(crate) struct Attr {
    pub name: String,
    pub positional: Vec<AttrVal>,
    pub named: HashMap<String, AttrVal>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub(crate) enum AttrVal {
    Str(String),
    Int(u64),
    Bool(bool),
    Ident(String),
}

impl AttrVal {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            AttrVal::Str(s) | AttrVal::Ident(s) => Some(s.as_str()),
            _ => None,
        }
    }
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            AttrVal::Int(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            AttrVal::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct HelperFn {
    pub params: Vec<String>,
    pub body: Expr,
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    helpers: HashMap<String, HelperFn>,
}

impl Parser {
    fn new(toks: Vec<Token>) -> Self {
        Self {
            toks,
            pos: 0,
            helpers: HashMap::new(),
        }
    }

    fn peek(&self) -> &Token {
        &self.toks[self.pos.min(self.toks.len() - 1)]
    }

    fn advance(&mut self) -> Token {
        let t = self.peek().clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, expected: &Tok) -> bool {
        if &self.peek().kind == expected {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &Tok) -> Result<Token> {
        if &self.peek().kind == expected {
            Ok(self.advance())
        } else {
            bail!(
                "expected {:?}, found {:?} at {}",
                expected,
                self.peek().kind,
                self.peek().span
            )
        }
    }

    fn expect_ident(&mut self) -> Result<(String, Span)> {
        let t = self.advance();
        match t.kind {
            Tok::Ident(s) => Ok((s, t.span)),
            other => bail!("expected identifier, found {other:?} at {}", t.span),
        }
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(&self.peek().kind, Tok::Ident(s) if s == kw)
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn skip_semis(&mut self) {
        while self.eat(&Tok::Semi) {}
    }

    fn parse_attrs(&mut self) -> Result<Vec<Attr>> {
        let mut attrs = Vec::new();
        while self.peek().kind == Tok::At {
            let at = self.advance();
            let (name, _) = self.expect_ident()?;
            let mut positional = Vec::new();
            let mut named = HashMap::new();
            if self.eat(&Tok::LParen) {
                while self.peek().kind != Tok::RParen && self.peek().kind != Tok::Eof {
                    // Lookahead for `key = val`
                    let is_named = matches!(self.peek().kind, Tok::Ident(_))
                        && self.toks.get(self.pos + 1).is_some_and(|t| t.kind == Tok::Eq);
                    if is_named {
                        let (k, _) = self.expect_ident()?;
                        self.expect(&Tok::Eq)?;
                        let v = self.parse_attr_val()?;
                        named.insert(k, v);
                    } else {
                        positional.push(self.parse_attr_val()?);
                    }
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(&Tok::RParen)?;
            }
            let is_standalone = name == "xfree" || name == "secure";
            attrs.push(Attr {
                name,
                positional,
                named,
                span: at.span,
            });
            if is_standalone {
                break;
            }
        }
        Ok(attrs)
    }

    fn parse_attr_val(&mut self) -> Result<AttrVal> {
        let t = self.advance();
        match t.kind {
            Tok::Str(s) => Ok(AttrVal::Str(s)),
            Tok::Int(v) => Ok(AttrVal::Int(v)),
            Tok::Ident(s) if s == "true" => Ok(AttrVal::Bool(true)),
            Tok::Ident(s) if s == "false" => Ok(AttrVal::Bool(false)),
            Tok::Ident(s) => Ok(AttrVal::Ident(s)),
            other => bail!("unexpected attribute value {other:?} at {}", t.span),
        }
    }

    /// Parse a pure Cameo helper `fn name(p1, p2) { return expr }` (or expression body).
    fn parse_helper_fn(&mut self) -> Result<(String, HelperFn)> {
        let (name, _) = self.expect_ident()?;
        self.expect(&Tok::LParen)?;
        let mut params = Vec::new();
        while self.peek().kind != Tok::RParen && self.peek().kind != Tok::Eof {
            let (pname, _) = self.expect_ident()?;
            // Optional `: type`
            if self.eat(&Tok::Colon) {
                let _ = self.expect_ident()?;
            }
            params.push(pname);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RParen)?;
        // Optional return type `: type`
        if self.eat(&Tok::Colon) {
            let _ = self.expect_ident()?;
        }
        self.expect(&Tok::LBrace)?;
        self.skip_semis();
        let _ = self.eat_kw("return");
        let body = self.parse_expr()?;
        self.skip_semis();
        self.expect(&Tok::RBrace)?;
        Ok((name, HelperFn { params, body }))
    }

    fn parse_file(&mut self) -> Result<Contract> {
        let mut contract: Option<Contract> = None;
        while self.peek().kind != Tok::Eof {
            self.skip_semis();
            if self.peek().kind == Tok::Eof {
                break;
            }
            let attrs = self.parse_attrs()?;
            if let Some(cattr) = attrs.iter().find(|a| a.name == "contract") {
                if !self.eat_kw("fn") {
                    bail!("expected `fn` after `@contract(...)` at {}", self.peek().span);
                }
                let (cname, cspan) = self.expect_ident()?;
                self.expect(&Tok::LParen)?;
                self.expect(&Tok::RParen)?;
                let target_module = cattr
                    .named
                    .get("module")
                    .or_else(|| cattr.positional.first())
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        anyhow!("@contract requires `module = \"<rtl_module>\"` at {}", cattr.span)
                    })?
                    .to_string();
                let clock = if let Some(clk_str) = cattr.named.get("clock").and_then(|v| v.as_str())
                {
                    let parts: Vec<&str> = clk_str.split_whitespace().collect();
                    let (edge, sig) = match parts.as_slice() {
                        ["posedge", s] => (EdgeKind::PosEdge, (*s).to_string()),
                        ["negedge", s] => (EdgeKind::NegEdge, (*s).to_string()),
                        [s] => (EdgeKind::PosEdge, (*s).to_string()),
                        _ => bail!("invalid clock spec '{clk_str}' in @contract"),
                    };
                    Some(ClockDecl {
                        edge,
                        signal: sig,
                        span: cattr.span,
                    })
                } else {
                    None
                };
                let reset = if let Some(rst_str) = cattr.named.get("reset").and_then(|v| v.as_str())
                {
                    let cond = parse_inline_expr(rst_str, &self.helpers)?;
                    Some(ResetDecl {
                        cond,
                        span: cattr.span,
                    })
                } else {
                    None
                };

                let mut c = Contract {
                    name: cname,
                    target_module,
                    span: cspan,
                    params: Vec::new(),
                    clock,
                    reset,
                    symbolics: Vec::new(),
                    ghosts: Vec::new(),
                    updates: Vec::new(),
                    requires: Vec::new(),
                    invariants: Vec::new(),
                    lemmas: Vec::new(),
                    lets: Vec::new(),
                    operations: Vec::new(),
                    fairs: Vec::new(),
                    eventuallys: Vec::new(),
                    covers: Vec::new(),
                    uses: Vec::new(),
                    xfrees: Vec::new(),
                    secures: Vec::new(),
                    lean_proofs: Vec::new(),
                };

                self.expect(&Tok::LBrace)?;
                self.parse_contract_body(&mut c)?;
                self.expect(&Tok::RBrace)?;
                contract = Some(c);
            } else if self.eat_kw("fn") {
                let (hname, hfn) = self.parse_helper_fn()?;
                self.helpers.insert(hname, hfn);
            } else {
                bail!(
                    "expected `@contract(...) fn ...` or helper `fn ...`, found {:?} at {}",
                    self.peek().kind,
                    self.peek().span
                );
            }
        }
        contract.ok_or_else(|| anyhow!("no `@contract(...) fn ...` found in .cameo file"))
    }

    fn parse_contract_body(&mut self, c: &mut Contract) -> Result<()> {
        let mut op_index: HashMap<String, usize> = HashMap::new();
        while self.peek().kind != Tok::RBrace && self.peek().kind != Tok::Eof {
            self.skip_semis();
            if self.peek().kind == Tok::RBrace || self.peek().kind == Tok::Eof {
                break;
            }
            let attrs = self.parse_attrs()?;
            if attrs.is_empty() {
                // Allow inner pure helper `fn` declarations inside `@contract fn` too!
                if self.eat_kw("fn") {
                    let (hname, hfn) = self.parse_helper_fn()?;
                    self.helpers.insert(hname, hfn);
                    continue;
                }
                bail!(
                    "expected `@attribute` or helper `fn` inside @contract body, found {:?} at {}",
                    self.peek().kind,
                    self.peek().span
                );
            }

            let primary_idx = attrs.iter().position(|a| a.name != "lean").unwrap_or(0);
            let primary = &attrs[primary_idx];
            match primary.name.as_str() {
                "param" => {
                    let _ = self.eat_kw("let") || self.eat_kw("const");
                    let (pname, pspan) = self.expect_ident()?;
                    if self.eat(&Tok::Colon) {
                        let _ = self.expect_ident()?;
                    }
                    if self.eat(&Tok::Eq) {
                        let _ = self.parse_expr()?;
                    }
                    let constraint = match primary.named.get("where").and_then(|v| v.as_str()) {
                        Some(w) => Some(parse_inline_expr(w, &self.helpers)?),
                        None => None,
                    };
                    c.params.push(ParamDecl {
                        name: pname,
                        constraint,
                        span: pspan,
                    });
                }
                "symbolic" => {
                    let _ = self.eat_kw("let") || self.eat_kw("var");
                    let (sname, sspan) = self.expect_ident()?;
                    if self.eat(&Tok::Colon) {
                        let _ = self.expect_ident()?;
                    }
                    let kind = match primary
                        .named
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("anyconst")
                    {
                        "anyseq" => SymbolicKind::AnySeq,
                        _ => SymbolicKind::AnyConst,
                    };
                    let width = primary
                        .named
                        .get("width")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(1) as u32;
                    let signed = primary
                        .named
                        .get("signed")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    c.symbolics.push(SymbolicDecl {
                        name: sname,
                        width,
                        signed,
                        kind,
                        span: sspan,
                    });
                }
                "ghost" => {
                    let _ = self.eat_kw("var") || self.eat_kw("let");
                    let (gname, gspan) = self.expect_ident()?;
                    if self.eat(&Tok::Colon) {
                        let _ = self.expect_ident()?;
                    }
                    let init = if self.eat(&Tok::Eq) {
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    let width = primary
                        .named
                        .get("width")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(1) as u32;
                    let signed = primary
                        .named
                        .get("signed")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    c.ghosts.push(GhostDecl {
                        name: gname,
                        width,
                        signed,
                        init,
                        span: gspan,
                    });
                }
                "update" => {
                    let _ = self.eat_kw("fn");
                    let (_, uspan) = self.expect_ident()?;
                    self.expect(&Tok::LParen)?;
                    self.expect(&Tok::RParen)?;
                    self.expect(&Tok::LBrace)?;
                    let stmts = self.parse_update_stmts()?;
                    self.expect(&Tok::RBrace)?;
                    c.updates.push(UpdateBlock { stmts, span: uspan });
                }
                "let" => {
                    let _ = self.eat_kw("let") || self.eat_kw("var");
                    let (name, lspan) = self.expect_ident()?;
                    self.expect(&Tok::Eq)?;
                    let expr = self.parse_expr()?;
                    c.lets.push(vf_dsl::ast::LetDecl {
                        name,
                        expr,
                        span: lspan,
                    });
                }
                "require" | "lemma" | "invariant" | "fair" | "eventually" | "cover" => {
                    let kind = primary.name.clone();
                    let _ = self.eat_kw("let") || self.eat_kw("var");
                    let (label, lspan) = self.expect_ident()?;
                    self.expect(&Tok::Eq)?;
                    let expr = self.parse_expr()?;
                    let le = LabeledExpr {
                        label: label.clone(),
                        expr,
                        span: lspan,
                    };
                    match kind.as_str() {
                        "require" => c.requires.push(le),
                        "lemma" => c.lemmas.push(le),
                        "invariant" => c.invariants.push(le),
                        "fair" => c.fairs.push(le),
                        "eventually" => c.eventuallys.push(le),
                        "cover" => c.covers.push(le),
                        _ => unreachable!(),
                    }
                    for a in attrs.iter().filter(|a| a.name == "lean") {
                        let thm = a
                            .named
                            .get("theorem")
                            .or_else(|| a.positional.first())
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| anyhow!("@lean requires `theorem = \"...\"` at {}", a.span))?
                            .to_string();
                        let bind_label = a
                            .named
                            .get("label")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("{label}_lean"));
                        c.lean_proofs.push(LeanProofBinding {
                            label: bind_label,
                            theorem: thm,
                            prop_ref: Some(label.clone()),
                            span: a.span,
                        });
                    }
                }
                "operation" => {
                    let when_str = primary
                        .named
                        .get("when")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            anyhow!("@operation requires `when = \"<trigger>\"` at {}", primary.span)
                        })?;
                    let trigger = parse_inline_expr(when_str, &self.helpers)?;

                    let parse_timing = |attr: &Attr, helpers: &HashMap<String, HelperFn>| -> Result<EnsureTiming> {
                        if let Some(n) = attr.named.get("after").and_then(|v| v.as_u64()) {
                            Ok(EnsureTiming::After(n as u32))
                        } else if let Some(w) = attr.named.get("within").and_then(|v| v.as_str()) {
                            let (lo_s, hi_s) = w
                                .split_once("..")
                                .ok_or_else(|| anyhow!("invalid within range '{w}' (expected lo..hi)"))?;
                            Ok(EnsureTiming::Within(lo_s.trim().parse()?, hi_s.trim().parse()?))
                        } else if let Some(u) = attr.named.get("until").and_then(|v| v.as_str()) {
                            Ok(EnsureTiming::Until(parse_inline_expr(u, helpers)?))
                        } else if attr
                            .named
                            .get("eventually")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                        {
                            Ok(EnsureTiming::Eventually)
                        } else {
                            Ok(EnsureTiming::After(1))
                        }
                    };

                    if self.eat_kw("fn") {
                        // Nested block form: `@operation(when = "...") fn op_name() { @ensure(...) let ... }`
                        let (op_name, ospan) = self.expect_ident()?;
                        self.expect(&Tok::LParen)?;
                        self.expect(&Tok::RParen)?;
                        self.expect(&Tok::LBrace)?;
                        let mut ensures = Vec::new();
                        while self.peek().kind != Tok::RBrace && self.peek().kind != Tok::Eof {
                            self.skip_semis();
                            if self.peek().kind == Tok::RBrace || self.peek().kind == Tok::Eof {
                                break;
                            }
                            let eattrs = self.parse_attrs()?;
                            let eattr = eattrs
                                .iter()
                                .find(|a| a.name == "ensure")
                                .ok_or_else(|| {
                                    anyhow!(
                                        "expected `@ensure(...)` inside `@operation fn {op_name}` at {}",
                                        self.peek().span
                                    )
                                })?;
                            let timing = parse_timing(eattr, &self.helpers)?;
                            let _ = self.eat_kw("let") || self.eat_kw("var");
                            let (label, lspan) = self.expect_ident()?;
                            self.expect(&Tok::Eq)?;
                            let response = self.parse_expr()?;
                            ensures.push(EnsureClause {
                                label,
                                timing,
                                response,
                                span: lspan,
                            });
                            self.skip_semis();
                        }
                        self.expect(&Tok::RBrace)?;
                        if let Some(&idx) = op_index.get(&op_name) {
                            c.operations[idx].ensures.extend(ensures);
                        } else {
                            let idx = c.operations.len();
                            op_index.insert(op_name.clone(), idx);
                            c.operations.push(Operation {
                                name: op_name,
                                trigger,
                                ensures,
                                span: ospan,
                            });
                        }
                    } else {
                        // Single-line shorthand: `@operation(name = "...", when = "...", after = 1) let ... = ...`
                        let _ = self.eat_kw("let") || self.eat_kw("var");
                        let (label, lspan) = self.expect_ident()?;
                        self.expect(&Tok::Eq)?;
                        let response = self.parse_expr()?;
                        let op_name = primary
                            .named
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or(&label)
                            .to_string();
                        let timing = parse_timing(primary, &self.helpers)?;
                        let ens = EnsureClause {
                            label,
                            timing,
                            response,
                            span: lspan,
                        };
                        if let Some(&idx) = op_index.get(&op_name) {
                            c.operations[idx].ensures.push(ens);
                        } else {
                            let idx = c.operations.len();
                            op_index.insert(op_name.clone(), idx);
                            c.operations.push(Operation {
                                name: op_name,
                                trigger,
                                ensures: vec![ens],
                                span: primary.span,
                            });
                        }
                    }
                }
                "use" => {
                    let (protocol, uspan) = self.expect_ident()?;
                    self.expect(&Tok::LParen)?;
                    let mut args = Vec::new();
                    while self.peek().kind != Tok::RParen && self.peek().kind != Tok::Eof {
                        args.push(self.parse_expr()?);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(&Tok::RParen)?;
                    c.uses.push(UseClause {
                        protocol,
                        args,
                        span: uspan,
                    });
                }
                "xfree" => {
                    let raw = primary
                        .positional
                        .first()
                        .or_else(|| primary.named.get("targets"))
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow!("@xfree requires target signal list at {}", primary.span))?;
                    let targets: Vec<String> = raw
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    c.xfrees.push(XFreeClause {
                        targets,
                        span: primary.span,
                    });
                }
                "secure" => {
                    let from_raw = primary
                        .named
                        .get("from")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow!("@secure requires `from = \"...\"` at {}", primary.span))?;
                    let to_raw = primary
                        .named
                        .get("to")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow!("@secure requires `to = \"...\"` at {}", primary.span))?;
                    let unless = match primary.named.get("unless").and_then(|v| v.as_str()) {
                        Some(u) => Some(parse_inline_expr(u, &self.helpers)?),
                        None => None,
                    };
                    c.secures.push(SecureClause {
                        sources: from_raw
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect(),
                        targets: to_raw
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect(),
                        unless,
                        span: primary.span,
                    });
                }
                "lean" => {
                    for (idx, a) in attrs.iter().enumerate() {
                        if a.name != "lean" {
                            continue;
                        }
                        let mut thm = a
                            .named
                            .get("theorem")
                            .or_else(|| a.positional.first())
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        let mut lbl = a
                            .named
                            .get("label")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        let prop_ref = a
                            .named
                            .get("prop")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        if idx + 1 == attrs.len() && (self.eat_kw("let") || self.eat_kw("var")) {
                            let (l, _) = self.expect_ident()?;
                            if lbl.is_none() {
                                lbl = Some(l);
                            }
                            if self.eat(&Tok::Eq) {
                                match &self.peek().kind {
                                    Tok::Str(s) if thm.is_none() => {
                                        thm = Some(s.clone());
                                        self.advance();
                                    }
                                    _ => {
                                        let _ = self.parse_expr()?;
                                    }
                                }
                            }
                        }
                        let theorem = thm.ok_or_else(|| {
                            anyhow!("@lean requires `theorem = \"<Module.thm>\"` at {}", a.span)
                        })?;
                        let label = lbl.unwrap_or_else(|| {
                            theorem
                                .rsplit('.')
                                .next()
                                .unwrap_or("lean_proof")
                                .to_string()
                        });
                        c.lean_proofs.push(LeanProofBinding {
                            label,
                            theorem,
                            prop_ref,
                            span: a.span,
                        });
                    }
                }
                other => bail!("unknown Cameo.Formal attribute `@{other}` at {}", primary.span),
            }
            if !matches!(
                primary.name.as_str(),
                "require" | "lemma" | "invariant" | "fair" | "eventually" | "cover" | "lean"
            ) {
                for a in attrs.iter().filter(|a| a.name == "lean") {
                    let thm = a
                        .named
                        .get("theorem")
                        .or_else(|| a.positional.first())
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| anyhow!("@lean requires `theorem = \"<Module.thm>\"` at {}", a.span))?
                        .to_string();
                    let label = a
                        .named
                        .get("label")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| thm.rsplit('.').next().unwrap_or("lean_proof").to_string());
                    let prop_ref = a.named.get("prop").and_then(|v| v.as_str()).map(|s| s.to_string());
                    c.lean_proofs.push(LeanProofBinding {
                        label,
                        theorem: thm,
                        prop_ref,
                        span: a.span,
                    });
                }
            }
            self.skip_semis();
        }
        Ok(())
    }

    fn parse_update_stmts(&mut self) -> Result<Vec<UpdateStmt>> {
        let mut stmts = Vec::new();
        while self.peek().kind != Tok::RBrace && self.peek().kind != Tok::Eof {
            self.skip_semis();
            if self.peek().kind == Tok::RBrace || self.peek().kind == Tok::Eof {
                break;
            }
            if self.eat_kw("if") {
                let span = self.peek().span;
                let cond = self.parse_expr()?;
                self.expect(&Tok::LBrace)?;
                let then_body = self.parse_update_stmts()?;
                self.expect(&Tok::RBrace)?;
                let else_body = if self.eat_kw("else") {
                    self.expect(&Tok::LBrace)?;
                    let eb = self.parse_update_stmts()?;
                    self.expect(&Tok::RBrace)?;
                    eb
                } else {
                    Vec::new()
                };
                stmts.push(UpdateStmt::If {
                    cond,
                    then_body,
                    else_body,
                    span,
                });
            } else {
                let (target, span) = self.expect_ident()?;
                self.expect(&Tok::Eq)?;
                let value = self.parse_expr()?;
                stmts.push(UpdateStmt::Assign {
                    target,
                    value,
                    span,
                });
            }
            self.skip_semis();
        }
        Ok(stmts)
    }

    fn parse_expr(&mut self) -> Result<Expr> {
        self.parse_implies()
    }

    fn parse_implies(&mut self) -> Result<Expr> {
        let left = self.parse_ternary()?;
        if self.eat(&Tok::Arrow) {
            let right = self.parse_implies()?;
            let span = left.span;
            return Ok(Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Implies,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            });
        }
        Ok(left)
    }

    fn parse_ternary(&mut self) -> Result<Expr> {
        if self.eat_kw("if") {
            let span = self.peek().span;
            let cond = self.parse_expr()?;
            self.expect(&Tok::LBrace)?;
            let then_expr = self.parse_expr()?;
            self.expect(&Tok::RBrace)?;
            if !self.eat_kw("else") {
                bail!("if-expression in Cameo.Formal requires `else {{ ... }}` at {span}");
            }
            self.expect(&Tok::LBrace)?;
            let else_expr = self.parse_expr()?;
            self.expect(&Tok::RBrace)?;
            return Ok(Expr {
                kind: ExprKind::Ternary {
                    cond: Box::new(cond),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                },
                span,
            });
        }
        let cond = self.parse_log_or()?;
        if self.eat(&Tok::Question) {
            let then_expr = self.parse_expr()?;
            self.expect(&Tok::Colon)?;
            let else_expr = self.parse_ternary()?;
            let span = cond.span;
            return Ok(Expr {
                kind: ExprKind::Ternary {
                    cond: Box::new(cond),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                },
                span,
            });
        }
        Ok(cond)
    }

    fn parse_log_or(&mut self) -> Result<Expr> {
        let mut left = self.parse_log_and()?;
        while self.eat(&Tok::LogOr) || self.eat_kw("or") {
            let right = self.parse_log_and()?;
            let span = left.span;
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::LogOr,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_log_and(&mut self) -> Result<Expr> {
        let mut left = self.parse_bit_or()?;
        while self.eat(&Tok::LogAnd) || self.eat_kw("and") {
            let right = self.parse_bit_or()?;
            let span = left.span;
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::LogAnd,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_bit_or(&mut self) -> Result<Expr> {
        let mut left = self.parse_bit_xor()?;
        while self.eat(&Tok::BitOr) {
            let right = self.parse_bit_xor()?;
            let span = left.span;
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitOr,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_bit_xor(&mut self) -> Result<Expr> {
        let mut left = self.parse_bit_and()?;
        while self.eat(&Tok::BitXor) {
            let right = self.parse_bit_and()?;
            let span = left.span;
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitXor,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_bit_and(&mut self) -> Result<Expr> {
        let mut left = self.parse_eq()?;
        while self.eat(&Tok::BitAnd) {
            let right = self.parse_eq()?;
            let span = left.span;
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitAnd,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_eq(&mut self) -> Result<Expr> {
        let mut left = self.parse_cmp()?;
        loop {
            let op = if self.eat(&Tok::EqEq) {
                BinOp::Eq
            } else if self.eat(&Tok::BangEq) {
                BinOp::Ne
            } else {
                break;
            };
            let right = self.parse_cmp()?;
            let span = left.span;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_cmp(&mut self) -> Result<Expr> {
        let mut left = self.parse_shift()?;
        loop {
            let op = if self.eat(&Tok::Lt) {
                BinOp::Lt
            } else if self.eat(&Tok::Le) {
                BinOp::Le
            } else if self.eat(&Tok::Gt) {
                BinOp::Gt
            } else if self.eat(&Tok::Ge) {
                BinOp::Ge
            } else {
                break;
            };
            let right = self.parse_shift()?;
            let span = left.span;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_shift(&mut self) -> Result<Expr> {
        let mut left = self.parse_add()?;
        loop {
            let op = if self.eat(&Tok::Shl) {
                BinOp::Shl
            } else if self.eat(&Tok::Shr) {
                BinOp::Shr
            } else if self.eat(&Tok::Ashr) {
                BinOp::AShr
            } else {
                break;
            };
            let right = self.parse_add()?;
            let span = left.span;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<Expr> {
        let mut left = self.parse_mul()?;
        loop {
            let op = if self.eat(&Tok::Plus) {
                BinOp::Add
            } else if self.eat(&Tok::Minus) {
                BinOp::Sub
            } else {
                break;
            };
            let right = self.parse_mul()?;
            let span = left.span;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<Expr> {
        let mut left = self.parse_unary()?;
        loop {
            let op = if self.eat(&Tok::Star) {
                BinOp::Mul
            } else if self.eat(&Tok::Slash) {
                BinOp::Div
            } else if self.eat(&Tok::Percent) {
                BinOp::Mod
            } else {
                break;
            };
            let right = self.parse_unary()?;
            let span = left.span;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr> {
        let span = self.peek().span;
        if self.eat(&Tok::Bang) || self.eat_kw("not") {
            let e = self.parse_unary()?;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnOp::LogNot,
                    expr: Box::new(e),
                },
                span,
            });
        }
        if self.eat(&Tok::BitNot) {
            let e = self.parse_unary()?;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnOp::BitNot,
                    expr: Box::new(e),
                },
                span,
            });
        }
        if self.eat(&Tok::Minus) {
            let e = self.parse_unary()?;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnOp::Neg,
                    expr: Box::new(e),
                },
                span,
            });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr> {
        let mut expr = self.parse_primary()?;
        while self.eat(&Tok::LBracket) {
            let hi_tok = self.advance();
            let hi = match hi_tok.kind {
                Tok::Int(v) => v as u32,
                other => bail!("expected constant bit index, found {other:?} at {}", hi_tok.span),
            };
            let lo = if self.eat(&Tok::Colon) {
                let lo_tok = self.advance();
                match lo_tok.kind {
                    Tok::Int(v) => v as u32,
                    other => {
                        bail!("expected constant bit index, found {other:?} at {}", lo_tok.span)
                    }
                }
            } else {
                hi
            };
            self.expect(&Tok::RBracket)?;
            let span = expr.span;
            expr = Expr {
                kind: ExprKind::Slice {
                    expr: Box::new(expr),
                    hi,
                    lo,
                },
                span,
            };
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr> {
        let t = self.advance();
        match t.kind {
            Tok::Int(v) => Ok(Expr {
                kind: ExprKind::Int(v),
                span: t.span,
            }),
            Tok::SizedLit {
                width,
                signed,
                bits,
            } => Ok(Expr {
                kind: ExprKind::SizedLit {
                    width,
                    signed,
                    bits,
                },
                span: t.span,
            }),
            Tok::Ident(s) if s == "true" => Ok(Expr {
                kind: ExprKind::Bool(true),
                span: t.span,
            }),
            Tok::Ident(s) if s == "false" => Ok(Expr {
                kind: ExprKind::Bool(false),
                span: t.span,
            }),
            Tok::Ident(name) => {
                if self.eat(&Tok::LParen) {
                    let mut args = Vec::new();
                    while self.peek().kind != Tok::RParen && self.peek().kind != Tok::Eof {
                        args.push(self.parse_expr()?);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                    }
                    self.expect(&Tok::RParen)?;
                    Ok(lower_call(name, args, t.span, &self.helpers))
                } else if name == "initstate" {
                    Ok(Expr {
                        kind: ExprKind::InitState,
                        span: t.span,
                    })
                } else {
                    let mut full_name = name;
                    while self.eat(&Tok::Dot) {
                        let (seg, _) = self.expect_ident()?;
                        full_name.push('.');
                        full_name.push_str(&seg);
                    }
                    Ok(Expr {
                        kind: ExprKind::Ident(full_name),
                        span: t.span,
                    })
                }
            }
            Tok::LParen => {
                let inner = self.parse_expr()?;
                self.expect(&Tok::RParen)?;
                Ok(inner)
            }
            Tok::LBrace => {
                let mut parts = Vec::new();
                while self.peek().kind != Tok::RBrace && self.peek().kind != Tok::Eof {
                    parts.push(self.parse_expr()?);
                    if !self.eat(&Tok::Comma) {
                        break;
                    }
                }
                self.expect(&Tok::RBrace)?;
                Ok(Expr {
                    kind: ExprKind::Concat(parts),
                    span: t.span,
                })
            }
            other => bail!("unexpected token {other:?} in expression at {}", t.span),
        }
    }
}

pub(crate) fn lower_call(
    name: String,
    args: Vec<Expr>,
    span: Span,
    helpers: &HashMap<String, HelperFn>,
) -> Expr {
    if name == "implies" && args.len() == 2 {
        let mut it = args.into_iter();
        let l = it.next().unwrap();
        let r = it.next().unwrap();
        return Expr {
            kind: ExprKind::Binary {
                op: BinOp::Implies,
                left: Box::new(l),
                right: Box::new(r),
            },
            span,
        };
    }
    if name == "concat" {
        return Expr {
            kind: ExprKind::Concat(args),
            span,
        };
    }
    if let Some(h) = helpers.get(&name) {
        if h.params.len() == args.len() {
            let mut env = HashMap::new();
            for (p, a) in h.params.iter().zip(args.into_iter()) {
                env.insert(p.clone(), a);
            }
            return subst_expr(&h.body, &env);
        }
    }
    Expr {
        kind: ExprKind::Call { name, args },
        span,
    }
}

pub(crate) fn subst_expr(e: &Expr, env: &HashMap<String, Expr>) -> Expr {
    let kind = match &e.kind {
        ExprKind::Ident(s) => {
            if let Some(rep) = env.get(s) {
                return rep.clone();
            }
            ExprKind::Ident(s.clone())
        }
        ExprKind::Unary { op, expr } => ExprKind::Unary {
            op: *op,
            expr: Box::new(subst_expr(expr, env)),
        },
        ExprKind::Binary { op, left, right } => ExprKind::Binary {
            op: *op,
            left: Box::new(subst_expr(left, env)),
            right: Box::new(subst_expr(right, env)),
        },
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => ExprKind::Ternary {
            cond: Box::new(subst_expr(cond, env)),
            then_expr: Box::new(subst_expr(then_expr, env)),
            else_expr: Box::new(subst_expr(else_expr, env)),
        },
        ExprKind::Call { name, args } => ExprKind::Call {
            name: name.clone(),
            args: args.iter().map(|a| subst_expr(a, env)).collect(),
        },
        ExprKind::Slice { expr, hi, lo } => ExprKind::Slice {
            expr: Box::new(subst_expr(expr, env)),
            hi: *hi,
            lo: *lo,
        },
        ExprKind::Concat(parts) => {
            ExprKind::Concat(parts.iter().map(|p| subst_expr(p, env)).collect())
        }
        other => other.clone(),
    };
    Expr { kind, span: e.span }
}

pub(crate) fn parse_inline_expr(src: &str, helpers: &HashMap<String, HelperFn>) -> Result<Expr> {
    let toks = lex(src)?;
    let mut p = Parser::new(toks);
    p.helpers = helpers.clone();
    p.parse_expr()
}

pub fn parse_cameo_native(src: &str) -> Result<Contract> {
    let toks = lex(src)?;
    let mut p = Parser::new(toks);
    p.parse_file()
}
