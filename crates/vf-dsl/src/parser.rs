use anyhow::{bail, Result};

use crate::ast::*;
use crate::lexer::{tokenize, Span, Token, TokenKind};

pub fn parse_contract(src: &str) -> Result<Contract> {
    let tokens = tokenize(src)?;
    let mut p = Parser { tokens, pos: 0 };
    let c = p.parse_contract()?;
    if !p.at(&TokenKind::Eof) {
        bail!(
            "unexpected trailing token {:?} at {}",
            p.peek().kind,
            p.peek().span
        );
    }
    Ok(c)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn at(&self, kind: &TokenKind) -> bool {
        &self.peek().kind == kind
    }

    fn at_kw(&self, kw: &str) -> bool {
        matches!(&self.peek().kind, TokenKind::Ident(s) if s == kw)
    }

    fn next(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn expect(&mut self, expected: TokenKind) -> Result<Span> {
        let tok = self.next();
        if tok.kind == expected {
            Ok(tok.span)
        } else {
            bail!(
                "expected {:?}, found {:?} at {}",
                expected,
                tok.kind,
                tok.span
            )
        }
    }

    fn expect_kw(&mut self, kw: &str) -> Result<Span> {
        let tok = self.next();
        if matches!(&tok.kind, TokenKind::Ident(s) if s == kw) {
            Ok(tok.span)
        } else {
            bail!(
                "expected keyword '{kw}', found {:?} at {}",
                tok.kind,
                tok.span
            )
        }
    }

    fn expect_ident(&mut self) -> Result<(String, Span)> {
        let tok = self.next();
        if let TokenKind::Ident(s) = tok.kind {
            Ok((s, tok.span))
        } else {
            bail!("expected identifier, found {:?} at {}", tok.kind, tok.span)
        }
    }

    fn expect_u32(&mut self) -> Result<(u32, Span)> {
        let tok = self.next();
        if let TokenKind::Int(v) = tok.kind {
            let v32 = u32::try_from(v)
                .map_err(|_| anyhow::anyhow!("integer {v} exceeds u32 at {}", tok.span))?;
            Ok((v32, tok.span))
        } else {
            bail!("expected integer, found {:?} at {}", tok.kind, tok.span)
        }
    }

    fn parse_contract(&mut self) -> Result<Contract> {
        let span = self.expect_kw("contract")?;
        let (name, _) = self.expect_ident()?;
        self.expect_kw("for")?;
        let (target_module, _) = self.expect_ident()?;
        self.expect(TokenKind::LBrace)?;

        let mut contract = Contract {
            name,
            target_module,
            span,
            params: Vec::new(),
            clock: None,
            reset: None,
            symbolics: Vec::new(),
            ghosts: Vec::new(),
            lets: Vec::new(),
            updates: Vec::new(),
            requires: Vec::new(),
            lemmas: Vec::new(),
            invariants: Vec::new(),
            operations: Vec::new(),
            fairs: Vec::new(),
            eventuallys: Vec::new(),
            covers: Vec::new(),
            uses: Vec::new(),
            xfrees: Vec::new(),
            secures: Vec::new(),
            lean_proofs: Vec::new(),
        };

        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            if self.at_kw("parameter") {
                contract.params.push(self.parse_param()?);
            } else if self.at_kw("clock") {
                if contract.clock.is_some() {
                    bail!("duplicate `clock` declaration at {}", self.peek().span);
                }
                contract.clock = Some(self.parse_clock()?);
            } else if self.at_kw("reset") {
                if contract.reset.is_some() {
                    bail!("duplicate `reset` declaration at {}", self.peek().span);
                }
                contract.reset = Some(self.parse_reset()?);
            } else if self.at_kw("symbolic") {
                contract.symbolics.push(self.parse_symbolic()?);
            } else if self.at_kw("ghost") {
                contract.ghosts.push(self.parse_ghost()?);
            } else if self.at_kw("let") {
                contract.lets.push(self.parse_let()?);
            } else if self.at_kw("update") {
                contract.updates.push(self.parse_update()?);
            } else if self.at_kw("require") {
                contract.requires.push(self.parse_labeled_expr("require")?);
            } else if self.at_kw("lemma") {
                contract.lemmas.push(self.parse_labeled_expr("lemma")?);
            } else if self.at_kw("invariant") {
                contract
                    .invariants
                    .push(self.parse_labeled_expr("invariant")?);
            } else if self.at_kw("forall") {
                self.parse_forall(&mut contract)?;
            } else if self.at_kw("operation") {
                contract.operations.push(self.parse_operation()?);
            } else if self.at_kw("fair") {
                contract.fairs.push(self.parse_labeled_expr("fair")?);
            } else if self.at_kw("eventually") {
                contract
                    .eventuallys
                    .push(self.parse_labeled_expr("eventually")?);
            } else if self.at_kw("cover") {
                contract.covers.push(self.parse_labeled_expr("cover")?);
            } else if self.at_kw("use") {
                contract.uses.push(self.parse_use()?);
            } else if self.at_kw("xfree") {
                contract.xfrees.push(self.parse_xfree()?);
            } else if self.at_kw("secure") {
                contract.secures.push(self.parse_secure()?);
            } else if self.at_kw("lean") {
                contract.lean_proofs.push(self.parse_lean()?);
            } else {
                bail!(
                    "unexpected clause token {:?} at {}",
                    self.peek().kind,
                    self.peek().span
                );
            }
        }

        self.expect(TokenKind::RBrace)?;
        Ok(contract)
    }

    fn parse_param(&mut self) -> Result<ParamDecl> {
        let span = self.expect_kw("parameter")?;
        let (name, _) = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        if self.at_kw("int") || self.at_kw("integer") {
            self.next();
        } else {
            bail!(
                "expected parameter type `int` or `integer` at {}",
                self.peek().span
            );
        }
        let constraint = if self.at_kw("where") {
            self.next();
            Some(self.parse_expr()?)
        } else {
            None
        };
        self.expect(TokenKind::Semi)?;
        Ok(ParamDecl {
            name,
            constraint,
            span,
        })
    }

    fn parse_clock(&mut self) -> Result<ClockDecl> {
        let span = self.expect_kw("clock")?;
        let edge = if self.at_kw("posedge") {
            self.next();
            EdgeKind::PosEdge
        } else if self.at_kw("negedge") {
            self.next();
            EdgeKind::NegEdge
        } else {
            bail!(
                "expected `posedge` or `negedge` after `clock` at {}",
                self.peek().span
            );
        };
        let (signal, _) = self.expect_ident()?;
        self.expect(TokenKind::Semi)?;
        Ok(ClockDecl { edge, signal, span })
    }

    fn parse_reset(&mut self) -> Result<ResetDecl> {
        let span = self.expect_kw("reset")?;
        if self.at_kw("when") {
            self.next();
        }
        let cond = self.parse_expr()?;
        self.expect(TokenKind::Semi)?;
        Ok(ResetDecl { cond, span })
    }

    fn parse_logic_type(&mut self) -> Result<(u32, bool)> {
        if self.at_kw("bool") {
            self.next();
            return Ok((1, false));
        }
        self.expect_kw("logic")?;
        let width = if self.at(&TokenKind::LBracket) {
            self.next();
            let (w, wsp) = self.expect_u32()?;
            if w == 0 || w > 256 {
                bail!("logic width {w} must be in 1..=256 at {wsp}");
            }
            self.expect(TokenKind::RBracket)?;
            w
        } else {
            1
        };
        let signed = if self.at_kw("signed") {
            self.next();
            true
        } else {
            false
        };
        Ok((width, signed))
    }

    fn parse_symbolic(&mut self) -> Result<SymbolicDecl> {
        let span = self.expect_kw("symbolic")?;
        let kind = if self.at_kw("anyseq") {
            self.next();
            SymbolicKind::AnySeq
        } else if self.at_kw("anyconst") {
            self.next();
            SymbolicKind::AnyConst
        } else {
            SymbolicKind::AnyConst
        };
        let (name, _) = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let (width, signed) = self.parse_logic_type()?;
        self.expect(TokenKind::Semi)?;
        Ok(SymbolicDecl {
            name,
            width,
            signed,
            kind,
            span,
        })
    }

    fn parse_ghost(&mut self) -> Result<GhostDecl> {
        let span = self.expect_kw("ghost")?;
        let (name, _) = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let (width, signed) = self.parse_logic_type()?;
        let init = if self.at(&TokenKind::Eq) {
            self.next();
            Some(self.parse_expr()?)
        } else {
            None
        };
        self.expect(TokenKind::Semi)?;
        Ok(GhostDecl {
            name,
            width,
            signed,
            init,
            span,
        })
    }

    fn parse_update(&mut self) -> Result<UpdateBlock> {
        let span = self.expect_kw("update")?;
        self.expect(TokenKind::LBrace)?;
        let stmts = self.parse_update_stmts()?;
        self.expect(TokenKind::RBrace)?;
        Ok(UpdateBlock { stmts, span })
    }

    fn parse_update_stmts(&mut self) -> Result<Vec<UpdateStmt>> {
        let mut stmts = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            if self.at_kw("if") {
                stmts.push(self.parse_update_if()?);
            } else {
                let (target, span) = self.expect_ident()?;
                self.expect(TokenKind::Le)?;
                let value = self.parse_expr()?;
                self.expect(TokenKind::Semi)?;
                stmts.push(UpdateStmt::Assign {
                    target,
                    value,
                    span,
                });
            }
        }
        Ok(stmts)
    }

    fn parse_update_if(&mut self) -> Result<UpdateStmt> {
        let span = self.expect_kw("if")?;
        self.expect(TokenKind::LParen)?;
        let cond = self.parse_expr()?;
        self.expect(TokenKind::RParen)?;
        self.expect(TokenKind::LBrace)?;
        let then_body = self.parse_update_stmts()?;
        self.expect(TokenKind::RBrace)?;
        let else_body = if self.at_kw("else") {
            self.next();
            if self.at_kw("if") {
                vec![self.parse_update_if()?]
            } else {
                self.expect(TokenKind::LBrace)?;
                let b = self.parse_update_stmts()?;
                self.expect(TokenKind::RBrace)?;
                b
            }
        } else {
            Vec::new()
        };
        Ok(UpdateStmt::If {
            cond,
            then_body,
            else_body,
            span,
        })
    }

    fn parse_labeled_expr(&mut self, kw: &str) -> Result<LabeledExpr> {
        let span = self.expect_kw(kw)?;
        let (label, _) = self.expect_ident()?;
        self.expect(TokenKind::Colon)?;
        let expr = self.parse_expr()?;
        self.expect(TokenKind::Semi)?;
        Ok(LabeledExpr { label, expr, span })
    }

    fn parse_operation(&mut self) -> Result<Operation> {
        let span = self.expect_kw("operation")?;
        let (name, _) = self.expect_ident()?;
        self.expect_kw("when")?;
        let trigger = self.parse_expr()?;
        self.expect(TokenKind::LBrace)?;
        let mut ensures = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            ensures.push(self.parse_ensure()?);
        }
        self.expect(TokenKind::RBrace)?;
        if ensures.is_empty() {
            bail!("operation '{name}' at {span} must contain at least one `ensure` clause");
        }
        Ok(Operation {
            name,
            trigger,
            ensures,
            span,
        })
    }

    fn parse_ensure(&mut self) -> Result<EnsureClause> {
        let span = self.expect_kw("ensure")?;
        let (label, _) = self.expect_ident()?;
        let timing = if self.at_kw("after") {
            self.next();
            let (n, nsp) = self.expect_u32()?;
            if n == 0 {
                bail!("`after 0 cycles` is invalid at {nsp}; delay must be >= 1");
            }
            if self.at_kw("cycles") || self.at_kw("cycle") {
                self.next();
            } else {
                bail!("expected `cycles` after delay at {}", self.peek().span);
            }
            EnsureTiming::After(n)
        } else if self.at_kw("within") {
            self.next();
            let (lo, lsp) = self.expect_u32()?;
            self.expect(TokenKind::DotDot)?;
            let (hi, hsp) = self.expect_u32()?;
            if lo == 0 {
                bail!("`within 0..{hi}` is invalid at {lsp}; lower bound must be >= 1");
            }
            if lo > hi {
                bail!("`within {lo}..{hi}` has inverted bounds at {hsp}");
            }
            if self.at_kw("cycles") || self.at_kw("cycle") {
                self.next();
            } else {
                bail!("expected `cycles` after window at {}", self.peek().span);
            }
            EnsureTiming::Within(lo, hi)
        } else if self.at_kw("until") {
            self.next();
            let event = self.parse_expr()?;
            EnsureTiming::Until(event)
        } else if self.at_kw("on") {
            self.next();
            let event = self.parse_expr()?;
            EnsureTiming::On(event)
        } else if self.at_kw("eventually") {
            self.next();
            EnsureTiming::Eventually
        } else {
            bail!(
                "expected `after`, `within`, `until`, `on`, or `eventually` in `ensure {label}` at {}",
                self.peek().span
            );
        };
        self.expect(TokenKind::Colon)?;
        let response = self.parse_expr()?;
        self.expect(TokenKind::Semi)?;
        Ok(EnsureClause {
            label,
            timing,
            response,
            span,
        })
    }

    fn parse_let(&mut self) -> Result<LetDecl> {
        let span = self.expect_kw("let")?;
        let (name, _) = self.expect_ident()?;
        self.expect(TokenKind::Eq)?;
        let expr = self.parse_expr()?;
        self.expect(TokenKind::Semi)?;
        Ok(LetDecl { name, expr, span })
    }

    fn parse_forall(&mut self, contract: &mut Contract) -> Result<()> {
        let span = self.expect_kw("forall")?;
        let (var, _) = self.expect_ident()?;
        self.expect_kw("in")?;
        let (lo, _) = self.expect_u32()?;
        self.expect(TokenKind::DotDot)?;
        let (hi, hsp) = self.expect_u32()?;
        if lo >= hi {
            bail!("empty or inverted `forall {var} in {lo}..{hi}` range at {hsp}");
        }
        if hi - lo > 256 {
            bail!("`forall {var} in {lo}..{hi}` exceeds maximum unroll limit (256) at {span}");
        }
        self.expect(TokenKind::LBrace)?;
        let mut items: Vec<(&'static str, LabeledExpr)> = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            if self.at_kw("require") {
                items.push(("require", self.parse_labeled_expr("require")?));
            } else if self.at_kw("lemma") {
                items.push(("lemma", self.parse_labeled_expr("lemma")?));
            } else if self.at_kw("invariant") {
                items.push(("invariant", self.parse_labeled_expr("invariant")?));
            } else if self.at_kw("cover") {
                items.push(("cover", self.parse_labeled_expr("cover")?));
            } else {
                bail!(
                    "expected `require`, `lemma`, `invariant`, or `cover` inside `forall` at {}",
                    self.peek().span
                );
            }
        }
        self.expect(TokenKind::RBrace)?;
        for i in lo..hi {
            for (kind, item) in &items {
                let unrolled = LabeledExpr {
                    label: format!("{}_{i}", item.label),
                    expr: subst_expr_int(&item.expr, &var, i as u64),
                    span: item.span,
                };
                match *kind {
                    "require" => contract.requires.push(unrolled),
                    "lemma" => contract.lemmas.push(unrolled),
                    "invariant" => contract.invariants.push(unrolled),
                    "cover" => contract.covers.push(unrolled),
                    _ => unreachable!(),
                }
            }
        }
        Ok(())
    }

    fn parse_use(&mut self) -> Result<UseClause> {
        let span = self.expect_kw("use")?;
        let (protocol, _) = self.expect_ident()?;
        self.expect(TokenKind::LParen)?;
        let mut args = Vec::new();
        if !self.at(&TokenKind::RParen) {
            loop {
                args.push(self.parse_expr()?);
                if self.at(&TokenKind::Comma) {
                    self.next();
                } else {
                    break;
                }
            }
        }
        self.expect(TokenKind::RParen)?;
        self.expect(TokenKind::Semi)?;
        Ok(UseClause {
            protocol,
            args,
            span,
        })
    }

    fn parse_xfree(&mut self) -> Result<XFreeClause> {
        let span = self.expect_kw("xfree")?;
        let mut targets = Vec::new();
        loop {
            let (name, _) = self.expect_ident()?;
            targets.push(name);
            if self.at(&TokenKind::Comma) {
                self.next();
            } else {
                break;
            }
        }
        self.expect(TokenKind::Semi)?;
        Ok(XFreeClause { targets, span })
    }

    fn parse_secure(&mut self) -> Result<SecureClause> {
        let span = self.expect_kw("secure")?;
        let mut sources = Vec::new();
        loop {
            let (name, _) = self.expect_ident()?;
            sources.push(name);
            if self.at(&TokenKind::Comma) {
                self.next();
            } else {
                break;
            }
        }
        self.expect(TokenKind::ThinArrow)?;
        let mut targets = Vec::new();
        loop {
            let (name, _) = self.expect_ident()?;
            targets.push(name);
            if self.at(&TokenKind::Comma) {
                self.next();
            } else {
                break;
            }
        }
        let unless = if self.at_kw("unless") {
            self.next();
            Some(self.parse_expr()?)
        } else {
            None
        };
        self.expect(TokenKind::Semi)?;
        Ok(SecureClause {
            sources,
            targets,
            unless,
            span,
        })
    }

    fn parse_lean(&mut self) -> Result<LeanProofBinding> {
        let span = self.expect_kw("lean")?;
        let (label, _) = self.expect_ident()?;
        let prop_ref = if self.at_kw("for") {
            self.next();
            let (p, _) = self.expect_ident()?;
            Some(p)
        } else {
            None
        };
        self.expect(TokenKind::Colon)?;
        let theorem = match &self.peek().kind {
            TokenKind::Str(_) => {
                let tok = self.next();
                match tok.kind {
                    TokenKind::Str(s) => s,
                    _ => unreachable!(),
                }
            }
            TokenKind::Ident(_) => {
                let (s, _) = self.expect_ident()?;
                s
            }
            other => bail!("expected quoted Lean theorem name at {} (found {other:?})", self.peek().span),
        };
        self.expect(TokenKind::Semi)?;
        Ok(LeanProofBinding {
            label,
            theorem,
            prop_ref,
            span,
        })
    }

    // ---- Expression parser (precedence climbing) ----

    fn parse_expr(&mut self) -> Result<Expr> {
        self.parse_implies()
    }

    fn parse_implies(&mut self) -> Result<Expr> {
        let lhs = self.parse_ternary()?;
        if self.at(&TokenKind::FatArrow) {
            let span = self.next().span;
            let rhs = self.parse_implies()?;
            Ok(Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Implies,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            })
        } else {
            Ok(lhs)
        }
    }

    fn parse_ternary(&mut self) -> Result<Expr> {
        let cond = self.parse_log_or()?;
        if self.at(&TokenKind::Question) {
            let span = self.next().span;
            let then_expr = self.parse_expr()?;
            self.expect(TokenKind::Colon)?;
            let else_expr = self.parse_ternary()?;
            Ok(Expr {
                kind: ExprKind::Ternary {
                    cond: Box::new(cond),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                },
                span,
            })
        } else {
            Ok(cond)
        }
    }

    fn parse_log_or(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_log_and()?;
        while self.at(&TokenKind::OrOr) {
            let span = self.next().span;
            let rhs = self.parse_log_and()?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::LogOr,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_log_and(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_bit_or()?;
        while self.at(&TokenKind::AndAnd) {
            let span = self.next().span;
            let rhs = self.parse_bit_or()?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::LogAnd,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_or(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_bit_xor()?;
        while self.at(&TokenKind::Pipe) {
            let span = self.next().span;
            let rhs = self.parse_bit_xor()?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitOr,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_xor(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_bit_and()?;
        while self.at(&TokenKind::Caret) {
            let span = self.next().span;
            let rhs = self.parse_bit_and()?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitXor,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_bit_and(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_eq()?;
        while self.at(&TokenKind::Amp) {
            let span = self.next().span;
            let rhs = self.parse_eq()?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::BitAnd,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_rel()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::NotEq => BinOp::Ne,
                _ => break,
            };
            let span = self.next().span;
            let rhs = self.parse_rel()?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_rel(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_shift()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Lt => BinOp::Lt,
                TokenKind::Le => BinOp::Le,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::Ge => BinOp::Ge,
                _ => break,
            };
            let span = self.next().span;
            let rhs = self.parse_shift()?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Shl => BinOp::Shl,
                TokenKind::Shr => BinOp::Shr,
                TokenKind::AShr => BinOp::AShr,
                _ => break,
            };
            let span = self.next().span;
            let rhs = self.parse_add()?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            let span = self.next().span;
            let rhs = self.parse_mul()?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            let span = self.next().span;
            let rhs = self.parse_unary()?;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr> {
        let op = match self.peek().kind {
            TokenKind::Bang => Some(UnOp::LogNot),
            TokenKind::Tilde => Some(UnOp::BitNot),
            TokenKind::Minus => Some(UnOp::Neg),
            _ => None,
        };
        if let Some(op) = op {
            let span = self.next().span;
            let expr = self.parse_unary()?;
            return Ok(Expr {
                kind: ExprKind::Unary {
                    op,
                    expr: Box::new(expr),
                },
                span,
            });
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr> {
        let mut expr = self.parse_primary()?;
        while self.at(&TokenKind::LBracket) {
            let span = self.next().span;
            let (hi, _) = self.expect_u32()?;
            let lo = if self.at(&TokenKind::Colon) {
                self.next();
                self.expect_u32()?.0
            } else {
                hi
            };
            self.expect(TokenKind::RBracket)?;
            if lo > hi {
                bail!("invalid bit slice [{hi}:{lo}] at {span}");
            }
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
        let tok = self.next();
        match tok.kind {
            TokenKind::Int(v) => Ok(Expr {
                kind: ExprKind::Int(v),
                span: tok.span,
            }),
            TokenKind::SizedLit {
                width,
                signed,
                bits,
            } => Ok(Expr {
                kind: ExprKind::SizedLit {
                    width,
                    signed,
                    bits,
                },
                span: tok.span,
            }),
            TokenKind::Ident(name) => {
                if name == "true" {
                    return Ok(Expr {
                        kind: ExprKind::Bool(true),
                        span: tok.span,
                    });
                }
                if name == "false" {
                    return Ok(Expr {
                        kind: ExprKind::Bool(false),
                        span: tok.span,
                    });
                }
                if name == "initstate" {
                    return Ok(Expr {
                        kind: ExprKind::InitState,
                        span: tok.span,
                    });
                }
                if self.at(&TokenKind::LParen) {
                    self.next();
                    let mut args = Vec::new();
                    if !self.at(&TokenKind::RParen) {
                        loop {
                            args.push(self.parse_expr()?);
                            if self.at(&TokenKind::Comma) {
                                self.next();
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(TokenKind::RParen)?;
                    Ok(Expr {
                        kind: ExprKind::Call { name, args },
                        span: tok.span,
                    })
                } else {
                    Ok(Expr {
                        kind: ExprKind::Ident(name),
                        span: tok.span,
                    })
                }
            }
            TokenKind::LParen => {
                let inner = self.parse_expr()?;
                self.expect(TokenKind::RParen)?;
                Ok(inner)
            }
            TokenKind::LBrace => {
                // Support SystemVerilog-style replication `{N{expr}}` (and `{N{a, b}}`).
                if let TokenKind::Int(n) = self.peek().kind {
                    if self
                        .tokens
                        .get(self.pos + 1)
                        .is_some_and(|t| t.kind == TokenKind::LBrace)
                    {
                        let n_span = self.next().span;
                        let count = u32::try_from(n).map_err(|_| {
                            anyhow::anyhow!("replication count {n} exceeds u32 at {n_span}")
                        })?;
                        if count == 0 || count > 256 {
                            bail!(
                                "replication count {count} out of range 1..=256 at {n_span}"
                            );
                        }
                        self.expect(TokenKind::LBrace)?;
                        let mut inner_parts = Vec::new();
                        loop {
                            inner_parts.push(self.parse_expr()?);
                            if self.at(&TokenKind::Comma) {
                                self.next();
                            } else {
                                break;
                            }
                        }
                        self.expect(TokenKind::RBrace)?;
                        self.expect(TokenKind::RBrace)?;
                        let inner = if inner_parts.len() == 1 {
                            inner_parts.pop().unwrap()
                        } else {
                            Expr {
                                kind: ExprKind::Concat(inner_parts),
                                span: tok.span,
                            }
                        };
                        return Ok(Expr {
                            kind: ExprKind::Replicate {
                                count,
                                expr: Box::new(inner),
                            },
                            span: tok.span,
                        });
                    }
                }
                let mut parts = Vec::new();
                if !self.at(&TokenKind::RBrace) {
                    loop {
                        parts.push(self.parse_expr()?);
                        if self.at(&TokenKind::Comma) {
                            self.next();
                        } else {
                            break;
                        }
                    }
                }
                self.expect(TokenKind::RBrace)?;
                if parts.is_empty() {
                    bail!("empty concatenation `{{}}` at {}", tok.span);
                }
                Ok(Expr {
                    kind: ExprKind::Concat(parts),
                    span: tok.span,
                })
            }
            other => bail!("unexpected token {:?} in expression at {}", other, tok.span),
        }
    }
}

fn subst_expr_int(expr: &Expr, var: &str, val: u64) -> Expr {
    let kind = match &expr.kind {
        ExprKind::Ident(n) if n == var => ExprKind::Int(val),
        ExprKind::Bool(_)
        | ExprKind::InitState
        | ExprKind::Int(_)
        | ExprKind::SizedLit { .. }
        | ExprKind::Ident(_) => expr.kind.clone(),
        ExprKind::Unary { op, expr: e } => ExprKind::Unary {
            op: *op,
            expr: Box::new(subst_expr_int(e, var, val)),
        },
        ExprKind::Binary { op, left, right } => ExprKind::Binary {
            op: *op,
            left: Box::new(subst_expr_int(left, var, val)),
            right: Box::new(subst_expr_int(right, var, val)),
        },
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => ExprKind::Ternary {
            cond: Box::new(subst_expr_int(cond, var, val)),
            then_expr: Box::new(subst_expr_int(then_expr, var, val)),
            else_expr: Box::new(subst_expr_int(else_expr, var, val)),
        },
        ExprKind::Call { name, args } => ExprKind::Call {
            name: name.clone(),
            args: args.iter().map(|a| subst_expr_int(a, var, val)).collect(),
        },
        ExprKind::Slice { expr: e, hi, lo } => ExprKind::Slice {
            expr: Box::new(subst_expr_int(e, var, val)),
            hi: *hi,
            lo: *lo,
        },
        ExprKind::Concat(parts) => ExprKind::Concat(
            parts.iter().map(|p| subst_expr_int(p, var, val)).collect(),
        ),
        ExprKind::Replicate { count, expr: e } => ExprKind::Replicate {
            count: *count,
            expr: Box::new(subst_expr_int(e, var, val)),
        },
    };
    Expr {
        kind,
        span: expr.span,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_contract;
    use crate::fmt::format_contract;

    #[test]
    fn parses_all_comment_styles_and_positions() {
        let src = r#"
// Leading C++-style line comment
# Leading hash/shell-style line comment
/* Leading multi-line
   block comment with symbols: => && || // # */
contract /* inline block */ CommentedSpec for my_rtl { // trailing line comment
    /**/ // empty block comment followed by line comment
    parameter DEPTH: int where DEPTH > 0; # trailing hash comment
    clock /* edge */ posedge /* sig */ clk;
    reset when !rst_n;

    symbolic tag: logic[8];
    ghost seen: logic[1] = 1'b0;

    update {
        // Update comment
        if (en /* guard */) {
            seen <= 1'b1; # mark seen
        }
    }

    require valid_div: (a / 2) == b; // slash division adjacent to comments
    invariant ratio_ok: (a / /* inline */ 2) <= DEPTH;
    operation fire when valid && ready {
        ensure done after 1 cycles: out_valid; /* trailing block */
    }
    cover hit: seen == 1'b1;
} // EOF comment without trailing newline"#;

        let c = parse_contract(src).expect("commented .vfc contract should parse cleanly");
        assert_eq!(c.name, "CommentedSpec");
        assert_eq!(c.target_module, "my_rtl");
        assert_eq!(c.params.len(), 1);
        assert_eq!(c.symbolics.len(), 1);
        assert_eq!(c.ghosts.len(), 1);
        assert_eq!(c.updates.len(), 1);
        assert_eq!(c.requires.len(), 1);
        assert_eq!(c.invariants.len(), 1);
        assert_eq!(c.operations.len(), 1);
        assert_eq!(c.covers.len(), 1);

        // Formatted output must itself re-parse and format idempotently.
        let f1 = format_contract(&c);
        let c2 = parse_contract(&f1).expect("formatted contract must parse");
        let f2 = format_contract(&c2);
        assert_eq!(f1, f2, "format_contract must be idempotent");
    }

    #[test]
    fn rejects_unterminated_block_comment_with_span() {
        let src = "contract Bad for m {\n    /* unterminated comment\n    clock posedge clk;\n}\n";
        let err = parse_contract(src).expect_err("unterminated block comment must fail");
        let msg = format!("{err}");
        assert!(
            msg.contains("unterminated block comment") && msg.contains("2:5"),
            "unexpected error message: {msg}"
        );
    }

    #[test]
    fn parses_and_formats_vfc_v1_1_enhancements() {
        let src = r#"
// Exercise all .vfc v1.1 ergonomic enhancements
contract VfcV11Showcase for my_div {
    clock posedge clk;
    let is_ready = !initstate && !rst;
    let sign_ext = sext(a, 16) >>> 2;
    let rep_mask = {4{en}};

    require start_in_rst: initstate => rst;

    lemma helper_ok: is_ready => (zext(a, 16) == {8'd0, a});

    forall i in 0..4 {
        invariant lane_ok: is_ready => ((rep_mask >> i) & 1) == (en ? 1 : 0);
        cover lane_hit: is_ready && ((rep_mask >> i) & 1) == 1;
    }

    operation run_op when is_ready && start {
        ensure done_matches on done: out == (at_trigger(a) + at_trigger(b));
    }
}
"#;
        let c = parse_contract(src).expect("vfc v1.1 contract must parse cleanly");
        assert_eq!(c.lets.len(), 3);
        assert_eq!(c.lemmas.len(), 1);
        assert_eq!(c.invariants.len(), 4);
        assert_eq!(c.covers.len(), 4);
        assert_eq!(c.operations.len(), 1);

        let f1 = format_contract(&c);
        let c2 = parse_contract(&f1).expect("formatted vfc v1.1 must re-parse");
        let f2 = format_contract(&c2);
        assert_eq!(f1, f2, "format_contract must be idempotent for v1.1");

        let sva = crate::emit_sva::emit_sva(&c, None);
        assert!(sva.contains("$initstate") && sva.contains("lemma_helper_ok") && sva.contains("[->1]"), "{sva}");
    }
}

