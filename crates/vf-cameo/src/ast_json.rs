//! Canonical `cameo.ast.v1` JSON AST consumer (`cameo ast --no-check <file.cameo>`).
//! Lowers Cameo 1.0 AST declarations + `@attributes` directly into `vf_dsl::ast::Contract`.

use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::collections::HashMap;
use vf_dsl::ast::{
    BinOp, ClockDecl, Contract, EdgeKind, EnsureClause, EnsureTiming, Expr, ExprKind, GhostDecl,
    LabeledExpr, LeanProofBinding, Operation, ParamDecl, ResetDecl, SecureClause, SymbolicDecl,
    SymbolicKind, UnOp, UpdateBlock, UpdateStmt, UseClause, XFreeClause,
};
use vf_dsl::lexer::Span;

use crate::native_parser::{lower_call, parse_inline_expr, HelperFn};

fn span_of(v: &Value) -> Span {
    Span {
        line: v.get("line").and_then(|x| x.as_u64()).unwrap_or(1) as usize,
        col: v.get("col").and_then(|x| x.as_u64()).unwrap_or(1) as usize,
    }
}

fn attr_str<'a>(attr: &'a Value, named: &str, pos_idx: Option<usize>) -> Option<&'a str> {
    let args = attr.get("args")?.as_array()?;
    for a in args {
        if a.get("name").and_then(|n| n.as_str()) == Some(named) {
            return expr_as_str(a.get("value")?);
        }
    }
    if let Some(idx) = pos_idx {
        if let Some(a) = args.get(idx) {
            if a.get("name").is_none() {
                return expr_as_str(a.get("value")?);
            }
        }
    }
    None
}

fn attr_u64(attr: &Value, named: &str) -> Option<u64> {
    let args = attr.get("args")?.as_array()?;
    for a in args {
        if a.get("name").and_then(|n| n.as_str()) == Some(named) {
            let val = a.get("value")?;
            if val.get("kind").and_then(|k| k.as_str()) == Some("NumberExpr") {
                return val.get("value").and_then(|n| n.as_u64());
            }
        }
    }
    None
}

fn attr_bool(attr: &Value, named: &str) -> Option<bool> {
    let args = attr.get("args")?.as_array()?;
    for a in args {
        if a.get("name").and_then(|n| n.as_str()) == Some(named) {
            let val = a.get("value")?;
            if val.get("kind").and_then(|k| k.as_str()) == Some("BoolExpr") {
                return val.get("value").and_then(|b| b.as_bool());
            }
        }
    }
    None
}

fn expr_as_str(v: &Value) -> Option<&str> {
    match v.get("kind").and_then(|k| k.as_str()) {
        Some("StringExpr") => v.get("value").and_then(|s| s.as_str()),
        Some("NameExpr") => v.get("name").and_then(|s| s.as_str()),
        _ => None,
    }
}

fn lower_json_expr(v: &Value, helpers: &HashMap<String, HelperFn>) -> Result<Expr> {
    let span = span_of(v);
    let kind = v.get("kind").and_then(|k| k.as_str()).unwrap_or("");
    match kind {
        "BoolExpr" => Ok(Expr {
            kind: ExprKind::Bool(v.get("value").and_then(|b| b.as_bool()).unwrap_or(false)),
            span,
        }),
        "NumberExpr" => {
            let n = v
                .get("value")
                .and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f as u64)))
                .unwrap_or(0);
            Ok(Expr {
                kind: ExprKind::Int(n),
                span,
            })
        }
        "NameExpr" => Ok(Expr {
            kind: ExprKind::Ident(
                v.get("name")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string(),
            ),
            span,
        }),
        "UnaryExpr" => {
            let op_s = v.get("op").and_then(|s| s.as_str()).unwrap_or("");
            let op = match op_s {
                "not" | "!" => UnOp::LogNot,
                "~" => UnOp::BitNot,
                "-" => UnOp::Neg,
                other => bail!("unsupported unary op '{other}' in cameo.ast.v1 at {span}"),
            };
            let inner = lower_json_expr(v.get("operand").ok_or_else(|| anyhow!("missing operand"))?, helpers)?;
            Ok(Expr {
                kind: ExprKind::Unary {
                    op,
                    expr: Box::new(inner),
                },
                span,
            })
        }
        "BinaryExpr" => {
            let op_s = v.get("op").and_then(|s| s.as_str()).unwrap_or("");
            let op = match op_s {
                "=>" => BinOp::Implies,
                "or" | "||" => BinOp::LogOr,
                "and" | "&&" => BinOp::LogAnd,
                "|" => BinOp::BitOr,
                "^" | "~" => BinOp::BitXor,
                "&" => BinOp::BitAnd,
                "==" => BinOp::Eq,
                "!=" | "~=" => BinOp::Ne,
                "<" => BinOp::Lt,
                "<=" => BinOp::Le,
                ">" => BinOp::Gt,
                ">=" => BinOp::Ge,
                "<<" => BinOp::Shl,
                ">>" => BinOp::Shr,
                ">>>" => BinOp::AShr,
                "+" => BinOp::Add,
                "-" => BinOp::Sub,
                "*" => BinOp::Mul,
                "/" | "//" => BinOp::Div,
                "%" => BinOp::Mod,
                other => bail!("unsupported binary op '{other}' in cameo.ast.v1 at {span}"),
            };
            let l = lower_json_expr(v.get("left").ok_or_else(|| anyhow!("missing left"))?, helpers)?;
            let r = lower_json_expr(v.get("right").ok_or_else(|| anyhow!("missing right"))?, helpers)?;
            Ok(Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(l),
                    right: Box::new(r),
                },
                span,
            })
        }
        "CallExpr" => {
            let callee = v.get("callee").ok_or_else(|| anyhow!("missing callee"))?;
            let name = callee
                .get("name")
                .and_then(|s| s.as_str())
                .ok_or_else(|| anyhow!("non-identifier callee in cameo.ast.v1 at {span}"))?
                .to_string();
            let mut args = Vec::new();
            if let Some(arr) = v.get("args").and_then(|a| a.as_array()) {
                for a in arr {
                    args.push(lower_json_expr(a, helpers)?);
                }
            }
            Ok(lower_call(name, args, span, helpers))
        }
        "IndexExpr" => {
            let obj = lower_json_expr(v.get("object").ok_or_else(|| anyhow!("missing object"))?, helpers)?;
            let key = v.get("key").ok_or_else(|| anyhow!("missing key"))?;
            let bit = key.get("value").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            Ok(Expr {
                kind: ExprKind::Slice {
                    expr: Box::new(obj),
                    hi: bit,
                    lo: bit,
                },
                span,
            })
        }
        "CastExpr" => lower_json_expr(v.get("expr").ok_or_else(|| anyhow!("missing cast expr"))?, helpers),
        other => bail!("unsupported expression kind '{other}' in cameo.ast.v1 at {span}"),
    }
}

fn lower_update_stats(stats: &[Value], helpers: &HashMap<String, HelperFn>) -> Result<Vec<UpdateStmt>> {
    let mut out = Vec::new();
    for st in stats {
        let span = span_of(st);
        match st.get("kind").and_then(|k| k.as_str()).unwrap_or("") {
            "AssignStat" => {
                let targets = st.get("targets").and_then(|a| a.as_array());
                let values = st.get("values").and_then(|a| a.as_array());
                if let (Some(ts), Some(vs)) = (targets, values) {
                    for (t, v) in ts.iter().zip(vs.iter()) {
                        let tname = t
                            .get("name")
                            .and_then(|s| s.as_str())
                            .ok_or_else(|| anyhow!("expected signal target in @update at {span}"))?
                            .to_string();
                        out.push(UpdateStmt::Assign {
                            target: tname,
                            value: lower_json_expr(v, helpers)?,
                            span,
                        });
                    }
                }
            }
            "IfStat" => {
                let branches = st.get("branches").and_then(|a| a.as_array()).cloned().unwrap_or_default();
                let mut else_stmts = match st.get("else").and_then(|a| a.as_array()) {
                    Some(e) => lower_update_stats(e, helpers)?,
                    None => Vec::new(),
                };
                for br in branches.iter().rev() {
                    let cond = lower_json_expr(br.get("cond").ok_or_else(|| anyhow!("missing if cond"))?, helpers)?;
                    let body = br.get("body").and_then(|a| a.as_array()).map(|b| lower_update_stats(b, helpers)).transpose()?.unwrap_or_default();
                    else_stmts = vec![UpdateStmt::If {
                        cond,
                        then_body: body,
                        else_body: else_stmts,
                        span,
                    }];
                }
                out.extend(else_stmts);
            }
            _ => {}
        }
    }
    Ok(out)
}

fn extract_helper(st: &Value, helpers: &HashMap<String, HelperFn>) -> Option<(String, HelperFn)> {
    let name = st.get("name")?.as_str()?.to_string();
    let body = st.get("body")?;
    let params: Vec<String> = body
        .get("params")?
        .as_array()?
        .iter()
        .filter_map(|p| p.get("name").and_then(|n| n.as_str()).map(String::from))
        .collect();
    let stmts = body.get("body")?.as_array()?;
    let ret = stmts
        .iter()
        .find(|s| s.get("kind").and_then(|k| k.as_str()) == Some("ReturnStat"))?;
    let val = ret.get("values")?.as_array()?.first()?;
    let expr = lower_json_expr(val, helpers).ok()?;
    Some((name, HelperFn { params, body: expr }))
}

/// Lower a canonical `cameo.ast.v1` JSON string into a `vf_dsl::ast::Contract`.
pub fn parse_cameo_ast_json(json_str: &str) -> Result<Contract> {
    let root: Value = serde_json::from_str(json_str)?;
    if root.get("schema").and_then(|s| s.as_str()) != Some("cameo.ast.v1") {
        bail!("expected JSON with schema == \"cameo.ast.v1\"");
    }
    let body = root
        .get("body")
        .and_then(|b| b.as_array())
        .ok_or_else(|| anyhow!("cameo.ast.v1 JSON missing `body` array"))?;

    let mut helpers: HashMap<String, HelperFn> = HashMap::new();
    let mut contract: Option<Contract> = None;

    for st in body {
        let kind = st.get("kind").and_then(|k| k.as_str()).unwrap_or("");
        let attrs = st
            .get("attributes")
            .and_then(|a| a.as_array())
            .cloned()
            .unwrap_or_default();

        if matches!(kind, "FunctionStat" | "LocalFunctionStat" | "GlobalFunctionStat") {
            if let Some(cattr) = attrs
                .iter()
                .find(|a| a.get("name").and_then(|n| n.as_str()) == Some("contract"))
            {
                let cname = st
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("CameoContract")
                    .to_string();
                let cspan = span_of(st);
                let target_module = attr_str(cattr, "module", Some(0))
                    .ok_or_else(|| anyhow!("@contract requires `module = \"...\"`"))?
                    .to_string();
                let clock = if let Some(clk_str) = attr_str(cattr, "clock", None) {
                    let parts: Vec<&str> = clk_str.split_whitespace().collect();
                    let (edge, sig) = match parts.as_slice() {
                        ["posedge", s] => (EdgeKind::PosEdge, (*s).to_string()),
                        ["negedge", s] => (EdgeKind::NegEdge, (*s).to_string()),
                        [s] => (EdgeKind::PosEdge, (*s).to_string()),
                        _ => bail!("invalid clock spec '{clk_str}'"),
                    };
                    Some(ClockDecl {
                        edge,
                        signal: sig,
                        span: cspan,
                    })
                } else {
                    None
                };
                let reset = if let Some(rst_str) = attr_str(cattr, "reset", None) {
                    Some(ResetDecl {
                        cond: parse_inline_expr(rst_str, &helpers)?,
                        span: cspan,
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

                let fn_stmts = st
                    .get("body")
                    .and_then(|b| b.get("body"))
                    .and_then(|b| b.as_array())
                    .cloned()
                    .unwrap_or_default();
                let mut op_index: HashMap<String, usize> = HashMap::new();

                for inner in &fn_stmts {
                    let ikind = inner.get("kind").and_then(|k| k.as_str()).unwrap_or("");
                    let iattrs = inner
                        .get("attributes")
                        .and_then(|a| a.as_array())
                        .cloned()
                        .unwrap_or_default();
                    if iattrs.is_empty() {
                        if matches!(ikind, "FunctionStat" | "LocalFunctionStat" | "GlobalFunctionStat")
                        {
                            if let Some((hn, hf)) = extract_helper(inner, &helpers) {
                                helpers.insert(hn, hf);
                            }
                        }
                        continue;
                    }
                    let primary = iattrs
                        .iter()
                        .find(|a| a.get("name").and_then(|n| n.as_str()) != Some("lean"))
                        .unwrap_or(&iattrs[0]);
                    let aname = primary.get("name").and_then(|n| n.as_str()).unwrap_or("");
                    let ispan = span_of(inner);

                    match aname {
                        "param" => {
                            let pname = inner
                                .get("names")
                                .and_then(|n| n.as_array())
                                .and_then(|a| a.first())
                                .and_then(|x| x.get("name").and_then(|s| s.as_str()).or_else(|| x.as_str()))
                                .unwrap_or("")
                                .to_string();
                            let constraint = match attr_str(primary, "where", None) {
                                Some(w) => Some(parse_inline_expr(w, &helpers)?),
                                None => None,
                            };
                            c.params.push(ParamDecl {
                                name: pname,
                                constraint,
                                span: ispan,
                            });
                        }
                        "symbolic" => {
                            let sname = inner
                                .get("names")
                                .and_then(|n| n.as_array())
                                .and_then(|a| a.first())
                                .and_then(|x| x.get("name").and_then(|s| s.as_str()).or_else(|| x.as_str()))
                                .unwrap_or("")
                                .to_string();
                            let skind = match attr_str(primary, "kind", None).unwrap_or("anyconst") {
                                "anyseq" => SymbolicKind::AnySeq,
                                _ => SymbolicKind::AnyConst,
                            };
                            let width = attr_u64(primary, "width").unwrap_or(1) as u32;
                            let signed = attr_bool(primary, "signed").unwrap_or(false);
                            c.symbolics.push(SymbolicDecl {
                                name: sname,
                                width,
                                signed,
                                kind: skind,
                                span: ispan,
                            });
                        }
                        "ghost" => {
                            let gname = inner
                                .get("names")
                                .and_then(|n| n.as_array())
                                .and_then(|a| a.first())
                                .and_then(|x| x.get("name").and_then(|s| s.as_str()).or_else(|| x.as_str()))
                                .unwrap_or("")
                                .to_string();
                            let init = inner
                                .get("values")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.first())
                                .map(|v| lower_json_expr(v, &helpers))
                                .transpose()?;
                            let width = attr_u64(primary, "width").unwrap_or(1) as u32;
                            let signed = attr_bool(primary, "signed").unwrap_or(false);
                            c.ghosts.push(GhostDecl {
                                name: gname,
                                width,
                                signed,
                                init,
                                span: ispan,
                            });
                        }
                        "update" => {
                            let ustmts = inner
                                .get("body")
                                .and_then(|b| b.get("body"))
                                .and_then(|b| b.as_array())
                                .map(|b| lower_update_stats(b, &helpers))
                                .transpose()?
                                .unwrap_or_default();
                            c.updates.push(UpdateBlock {
                                stmts: ustmts,
                                span: ispan,
                            });
                        }
                        "require" | "invariant" | "fair" | "eventually" | "cover" => {
                            let label = inner
                                .get("names")
                                .and_then(|n| n.as_array())
                                .and_then(|a| a.first())
                                .and_then(|x| x.get("name").and_then(|s| s.as_str()).or_else(|| x.as_str()))
                                .unwrap_or("prop")
                                .to_string();
                            let val = inner
                                .get("values")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.first())
                                .ok_or_else(|| anyhow!("@{aname} requires an initializer expression"))?;
                            let expr = lower_json_expr(val, &helpers)?;
                            let le = LabeledExpr {
                                label: label.clone(),
                                expr,
                                span: ispan,
                            };
                            match aname {
                                "require" => c.requires.push(le),
                                "invariant" => c.invariants.push(le),
                                "fair" => c.fairs.push(le),
                                "eventually" => c.eventuallys.push(le),
                                "cover" => c.covers.push(le),
                                _ => unreachable!(),
                            }
                            for a in &iattrs {
                                if a.get("name").and_then(|n| n.as_str()) == Some("lean") {
                                    let thm = attr_str(a, "theorem", Some(0))
                                        .ok_or_else(|| anyhow!("@lean requires `theorem = \"...\"`"))?
                                        .to_string();
                                    let bl = attr_str(a, "label", None)
                                        .map(|s| s.to_string())
                                        .unwrap_or_else(|| format!("{label}_lean"));
                                    c.lean_proofs.push(LeanProofBinding {
                                        label: bl,
                                        theorem: thm,
                                        prop_ref: Some(label.clone()),
                                        span: ispan,
                                    });
                                }
                            }
                        }
                        "operation" => {
                            let when_str = attr_str(primary, "when", None)
                                .ok_or_else(|| anyhow!("@operation requires `when = \"...\"`"))?;
                            let trigger = parse_inline_expr(when_str, &helpers)?;
                            let parse_json_timing = |attr: &Value| -> Result<EnsureTiming> {
                                if let Some(n) = attr_u64(attr, "after") {
                                    Ok(EnsureTiming::After(n as u32))
                                } else if let Some(w) = attr_str(attr, "within", None) {
                                    let (lo_s, hi_s) = w
                                        .split_once("..")
                                        .ok_or_else(|| anyhow!("invalid within '{w}'"))?;
                                    Ok(EnsureTiming::Within(lo_s.trim().parse()?, hi_s.trim().parse()?))
                                } else if let Some(u) = attr_str(attr, "until", None) {
                                    Ok(EnsureTiming::Until(parse_inline_expr(u, &helpers)?))
                                } else if attr_bool(attr, "eventually").unwrap_or(false) {
                                    Ok(EnsureTiming::Eventually)
                                } else {
                                    Ok(EnsureTiming::After(1))
                                }
                            };

                            if matches!(ikind, "FunctionStat" | "LocalFunctionStat" | "GlobalFunctionStat") {
                                let op_name = inner
                                    .get("name")
                                    .and_then(|n| n.as_str())
                                    .unwrap_or("op")
                                    .to_string();
                                let mut ensures = Vec::new();
                                let op_stmts = inner
                                    .get("body")
                                    .and_then(|b| b.get("body"))
                                    .and_then(|b| b.as_array())
                                    .cloned()
                                    .unwrap_or_default();
                                for est in &op_stmts {
                                    let eattrs = est
                                        .get("attributes")
                                        .and_then(|a| a.as_array())
                                        .cloned()
                                        .unwrap_or_default();
                                    let Some(eattr) = eattrs
                                        .iter()
                                        .find(|a| a.get("name").and_then(|n| n.as_str()) == Some("ensure"))
                                    else {
                                        continue;
                                    };
                                    let label = est
                                        .get("names")
                                        .and_then(|n| n.as_array())
                                        .and_then(|a| a.first())
                                        .and_then(|x| x.get("name").and_then(|s| s.as_str()).or_else(|| x.as_str()))
                                        .unwrap_or("ens")
                                        .to_string();
                                    let val = est
                                        .get("values")
                                        .and_then(|v| v.as_array())
                                        .and_then(|a| a.first())
                                        .ok_or_else(|| anyhow!("@ensure requires a response expression"))?;
                                    ensures.push(EnsureClause {
                                        label,
                                        timing: parse_json_timing(eattr)?,
                                        response: lower_json_expr(val, &helpers)?,
                                        span: span_of(est),
                                    });
                                }
                                if let Some(&idx) = op_index.get(&op_name) {
                                    c.operations[idx].ensures.extend(ensures);
                                } else {
                                    let idx = c.operations.len();
                                    op_index.insert(op_name.clone(), idx);
                                    c.operations.push(Operation {
                                        name: op_name,
                                        trigger,
                                        ensures,
                                        span: ispan,
                                    });
                                }
                            } else {
                                let label = inner
                                    .get("names")
                                    .and_then(|n| n.as_array())
                                    .and_then(|a| a.first())
                                    .and_then(|x| x.get("name").and_then(|s| s.as_str()).or_else(|| x.as_str()))
                                    .unwrap_or("op")
                                    .to_string();
                                let val = inner
                                    .get("values")
                                    .and_then(|v| v.as_array())
                                    .and_then(|a| a.first())
                                    .ok_or_else(|| anyhow!("@operation requires a response expression"))?;
                                let response = lower_json_expr(val, &helpers)?;
                                let op_name = attr_str(primary, "name", None)
                                    .unwrap_or(&label)
                                    .to_string();
                                let ens = EnsureClause {
                                    label,
                                    timing: parse_json_timing(primary)?,
                                    response,
                                    span: ispan,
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
                                        span: ispan,
                                    });
                                }
                            }
                        }
                        "use" => {
                            if let Some(call) = inner.get("call") {
                                let proto = call
                                    .get("callee")
                                    .and_then(|x| x.get("name"))
                                    .and_then(|s| s.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let mut args = Vec::new();
                                if let Some(arr) = call.get("args").and_then(|a| a.as_array()) {
                                    for a in arr {
                                        args.push(lower_json_expr(a, &helpers)?);
                                    }
                                }
                                c.uses.push(UseClause {
                                    protocol: proto,
                                    args,
                                    span: ispan,
                                });
                            }
                        }
                        "xfree" => {
                            let raw = attr_str(primary, "targets", Some(0)).unwrap_or("");
                            let targets = raw
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            c.xfrees.push(XFreeClause {
                                targets,
                                span: ispan,
                            });
                        }
                        "secure" => {
                            let from_raw = attr_str(primary, "from", None).unwrap_or("");
                            let to_raw = attr_str(primary, "to", None).unwrap_or("");
                            let unless = match attr_str(primary, "unless", None) {
                                Some(u) => Some(parse_inline_expr(u, &helpers)?),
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
                                span: ispan,
                            });
                        }
                        "lean" => {
                            let thm = attr_str(primary, "theorem", Some(0))
                                .ok_or_else(|| anyhow!("@lean requires `theorem = \"...\"`"))?
                                .to_string();
                            let lbl = attr_str(primary, "label", None)
                                .map(|s| s.to_string())
                                .or_else(|| {
                                    inner
                                        .get("names")
                                        .and_then(|n| n.as_array())
                                        .and_then(|a| a.first())
                                        .and_then(|x| x.get("name").and_then(|s| s.as_str()).or_else(|| x.as_str()))
                                        .map(|s| s.to_string())
                                })
                                .unwrap_or_else(|| {
                                    thm.rsplit('.').next().unwrap_or("lean_proof").to_string()
                                });
                            let prop_ref = attr_str(primary, "prop", None).map(|s| s.to_string());
                            c.lean_proofs.push(LeanProofBinding {
                                label: lbl,
                                theorem: thm,
                                prop_ref,
                                span: ispan,
                            });
                        }
                        _ => {}
                    }
                }

                contract = Some(c);
            } else if let Some((hn, hf)) = extract_helper(st, &helpers) {
                helpers.insert(hn, hf);
            }
        }
    }

    contract.ok_or_else(|| anyhow!("no `@contract(...) fn ...` found in cameo.ast.v1 JSON"))
}
