use std::fmt::Write;
use vf_dsl::ast::{
    BinOp, Contract, EdgeKind, EnsureTiming, Expr, ExprKind, SymbolicKind, UnOp, UpdateStmt,
};

fn fmt_expr(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::InitState => "initstate".to_string(),
        ExprKind::Int(v) => v.to_string(),
        ExprKind::SizedLit {
            width,
            signed,
            bits,
        } => {
            if *signed {
                format!("{width}'sb{bits}")
            } else {
                format!("{width}'b{bits}")
            }
        }
        ExprKind::Ident(s) => s.clone(),
        ExprKind::Unary { op, expr } => {
            let sym = match op {
                UnOp::LogNot => "!",
                UnOp::BitNot => "~",
                UnOp::Neg => "-",
            };
            format!("{sym}{}", fmt_expr_atom(expr))
        }
        ExprKind::Binary { op, left, right } => {
            let sym = match op {
                BinOp::Implies => "=>",
                BinOp::LogOr => "||",
                BinOp::LogAnd => "&&",
                BinOp::BitOr => "|",
                BinOp::BitXor => "^",
                BinOp::BitAnd => "&",
                BinOp::Eq => "==",
                BinOp::Ne => "!=",
                BinOp::Lt => "<",
                BinOp::Le => "<=",
                BinOp::Gt => ">",
                BinOp::Ge => ">=",
                BinOp::Shl => "<<",
                BinOp::Shr => ">>",
                BinOp::AShr => ">>>",
                BinOp::Add => "+",
                BinOp::Sub => "-",
                BinOp::Mul => "*",
                BinOp::Div => "/",
                BinOp::Mod => "%",
            };
            format!("{} {sym} {}", fmt_expr_atom(left), fmt_expr_atom(right))
        }
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => format!(
            "if {} {{ {} }} else {{ {} }}",
            fmt_expr(cond),
            fmt_expr(then_expr),
            fmt_expr(else_expr)
        ),
        ExprKind::Call { name, args } => {
            let a: Vec<String> = args.iter().map(fmt_expr).collect();
            format!("{name}({})", a.join(", "))
        }
        ExprKind::Slice { expr, hi, lo } => {
            if hi == lo {
                format!("{}[{hi}]", fmt_expr_atom(expr))
            } else {
                format!("{}[{hi}:{lo}]", fmt_expr_atom(expr))
            }
        }
        ExprKind::Concat(parts) => {
            let p: Vec<String> = parts.iter().map(fmt_expr).collect();
            format!("concat({})", p.join(", "))
        }
        ExprKind::Replicate { count, expr } => {
            let parts = vec![fmt_expr(expr); (*count).max(1) as usize];
            format!("concat({})", parts.join(", "))
        }
    }
}

fn fmt_expr_atom(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Binary { .. } | ExprKind::Ternary { .. } => format!("({})", fmt_expr(e)),
        _ => fmt_expr(e),
    }
}

fn emit_update_stmts(out: &mut String, stmts: &[UpdateStmt], indent: usize) {
    let pad = " ".repeat(indent);
    for st in stmts {
        match st {
            UpdateStmt::Assign { target, value, .. } => {
                let _ = writeln!(out, "{pad}{target} = {}", fmt_expr(value));
            }
            UpdateStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                let _ = writeln!(out, "{pad}if {} {{", fmt_expr(cond));
                emit_update_stmts(out, then_body, indent + 4);
                if else_body.is_empty() {
                    let _ = writeln!(out, "{pad}}}");
                } else {
                    let _ = writeln!(out, "{pad}}} else {{");
                    emit_update_stmts(out, else_body, indent + 4);
                    let _ = writeln!(out, "{pad}}}");
                }
            }
        }
    }
}

/// Losslessly emit a `vf_dsl::ast::Contract` into canonical Cameo.Formal (`.cameo`) syntax.
pub fn emit_cameo(c: &Contract) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// Cameo.Formal specification for `{}`", c.target_module);

    let mut attrs = vec![format!("module = \"{}\"", c.target_module)];
    if let Some(clk) = &c.clock {
        let edge = match clk.edge {
            EdgeKind::PosEdge => "posedge",
            EdgeKind::NegEdge => "negedge",
        };
        attrs.push(format!("clock = \"{edge} {}\"", clk.signal));
    }
    if let Some(rst) = &c.reset {
        attrs.push(format!("reset = \"{}\"", fmt_expr(&rst.cond)));
    }
    let _ = writeln!(out, "@contract({})", attrs.join(", "));
    let _ = writeln!(out, "fn {}() {{", c.name);

    for p in &c.params {
        if let Some(cons) = &p.constraint {
            let _ = writeln!(out, "    @param(where = \"{}\")", fmt_expr(cons));
        } else {
            let _ = writeln!(out, "    @param");
        }
        let _ = writeln!(out, "    let {}: int", p.name);
    }

    for s in &c.symbolics {
        let kind = match s.kind {
            SymbolicKind::AnyConst => "anyconst",
            SymbolicKind::AnySeq => "anyseq",
        };
        let mut s_args = vec![
            format!("kind = \"{kind}\""),
            format!("width = {}", s.width),
        ];
        if s.signed {
            s_args.push("signed = true".to_string());
        }
        let _ = writeln!(out, "    @symbolic({})", s_args.join(", "));
        let _ = writeln!(out, "    let {}", s.name);
    }

    for g in &c.ghosts {
        let mut g_args = vec![format!("width = {}", g.width)];
        if g.signed {
            g_args.push("signed = true".to_string());
        }
        let _ = writeln!(out, "    @ghost({})", g_args.join(", "));
        if let Some(init) = &g.init {
            let _ = writeln!(out, "    var {} = {}", g.name, fmt_expr(init));
        } else {
            let _ = writeln!(out, "    var {}", g.name);
        }
    }

    for (i, upd) in c.updates.iter().enumerate() {
        let _ = writeln!(out, "    @update");
        let _ = writeln!(out, "    fn update_{i}() {{");
        emit_update_stmts(&mut out, &upd.stmts, 8);
        let _ = writeln!(out, "    }}");
    }

    for l in &c.lets {
        let _ = writeln!(out, "    @let");
        let _ = writeln!(out, "    let {} = {}", l.name, fmt_expr(&l.expr));
    }

    for r in &c.requires {
        let _ = writeln!(out, "    @require");
        let _ = writeln!(out, "    let {} = {}", r.label, fmt_expr(&r.expr));
    }

    for lm in &c.lemmas {
        let _ = writeln!(out, "    @lemma");
        let _ = writeln!(out, "    let {} = {}", lm.label, fmt_expr(&lm.expr));
    }

    for inv in &c.invariants {
        let _ = writeln!(out, "    @invariant");
        let _ = writeln!(out, "    let {} = {}", inv.label, fmt_expr(&inv.expr));
    }

    for op in &c.operations {
        let trig = fmt_expr(&op.trigger);
        let _ = writeln!(out, "    @operation(when = \"{trig}\")");
        let _ = writeln!(out, "    fn {}() {{", op.name);
        for ens in &op.ensures {
            let timing = match &ens.timing {
                EnsureTiming::After(n) => format!("after = {n}"),
                EnsureTiming::Within(lo, hi) => format!("within = \"{lo}..{hi}\""),
                EnsureTiming::Until(e) => format!("until = \"{}\"", fmt_expr(e)),
                EnsureTiming::On(e) => format!("on = \"{}\"", fmt_expr(e)),
                EnsureTiming::Eventually => "eventually = true".to_string(),
            };
            let _ = writeln!(out, "        @ensure({timing})");
            let _ = writeln!(out, "        let {} = {}", ens.label, fmt_expr(&ens.response));
        }
        let _ = writeln!(out, "    }}");
    }

    for f in &c.fairs {
        let _ = writeln!(out, "    @fair");
        let _ = writeln!(out, "    let {} = {}", f.label, fmt_expr(&f.expr));
    }

    for ev in &c.eventuallys {
        let _ = writeln!(out, "    @eventually");
        let _ = writeln!(out, "    let {} = {}", ev.label, fmt_expr(&ev.expr));
    }

    for cov in &c.covers {
        let _ = writeln!(out, "    @cover");
        let _ = writeln!(out, "    let {} = {}", cov.label, fmt_expr(&cov.expr));
    }

    for u in &c.uses {
        let args: Vec<String> = u.args.iter().map(fmt_expr).collect();
        let _ = writeln!(out, "    @use");
        let _ = writeln!(out, "    {}({})", u.protocol, args.join(", "));
    }

    for xf in &c.xfrees {
        let _ = writeln!(out, "    @xfree(\"{}\")", xf.targets.join(", "));
    }

    for sec in &c.secures {
        let mut s_args = vec![
            format!("from = \"{}\"", sec.sources.join(", ")),
            format!("to = \"{}\"", sec.targets.join(", ")),
        ];
        if let Some(u) = &sec.unless {
            s_args.push(format!("unless = \"{}\"", fmt_expr(u)));
        }
        let _ = writeln!(out, "    @secure({})", s_args.join(", "));
    }

    for lp in &c.lean_proofs {
        let mut l_args = vec![
            format!("label = \"{}\"", lp.label),
            format!("theorem = \"{}\"", lp.theorem),
        ];
        if let Some(p) = &lp.prop_ref {
            l_args.push(format!("prop = \"{}\"", p));
        }
        let _ = writeln!(out, "    @lean({})", l_args.join(", "));
    }

    let _ = writeln!(out, "}}");
    out
}
