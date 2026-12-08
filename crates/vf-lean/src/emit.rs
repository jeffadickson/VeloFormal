use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use vf_dsl::ast::Contract;
use vf_dsl::ast::{BinOp, Expr as DslExpr, ExprKind as DslExprKind, UnOp};
use vf_engine::cache::module_fingerprint;
use vf_ir::passes::resolve_signal_alias;
use vf_ir::{ClockEdge, ClockSpec, ConstBits, ExprId, ExprKind, MemId, Module, SignalId, SignalKind};

#[derive(Debug, Clone)]
pub struct LeanEmitOptions {
    pub module_name: Option<String>,
    pub include_properties: bool,
}

impl Default for LeanEmitOptions {
    fn default() -> Self {
        Self {
            module_name: None,
            include_properties: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EmittedLean {
    pub lean_source: String,
    pub lean_module_name: String,
    pub rtl_hash: String,
    pub state_fields: Vec<String>,
    pub input_fields: Vec<String>,
    pub property_names: Vec<String>,
    pub bound_theorems: Vec<String>,
}

const LEAN_KEYWORDS: &[&str] = &[
    "if", "then", "else", "let", "in", "fun", "def", "theorem", "lemma", "structure", "where",
    "match", "with", "true", "false", "Prop", "Type", "Nat", "Bool", "BitVec", "State", "Inputs",
    "next", "init", "initPred", "end", "namespace", "import", "open", "by", "do", "return",
    "Outputs", "outputs", "ClockTick", "stepDomain",
];

fn san_ident(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len() + 2);
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            s.push(ch);
        } else {
            s.push('_');
        }
    }
    if s.is_empty()
        || s.chars().next().is_some_and(|c| c.is_ascii_digit())
        || LEAN_KEYWORDS.contains(&s.as_str())
    {
        format!("r_{s}")
    } else {
        s
    }
}

fn format_const_bits(c: &ConstBits) -> String {
    if c.is_zero() {
        return format!("0#{}", c.width);
    }
    if let Some(v) = c.to_u128() {
        return format!("{v}#{}", c.width);
    }
    // Arbitrary-width hex literal for bitvectors wider than 128 bits.
    let mut hex = String::new();
    let pad = (4 - (c.bits.len() % 4)) % 4;
    let padded = format!("{}{}", "0".repeat(pad), c.bits);
    for chunk in padded.as_bytes().chunks(4) {
        let mut nib = 0u8;
        for &b in chunk {
            nib = (nib << 1) | if b == b'1' { 1 } else { 0 };
        }
        let _ = write!(hex, "{nib:x}");
    }
    format!("BitVec.ofNat {} 0x{hex}", c.width)
}

#[derive(Clone)]
struct Naming {
    sig_names: HashMap<SignalId, String>,
    mem_names: HashMap<MemId, String>,
    state_sigs: HashSet<SignalId>,
    input_sigs: HashSet<SignalId>,
    comb_sigs: HashSet<SignalId>,
}

impl Naming {
    fn new(m: &Module) -> Self {
        let mut used = HashSet::new();
        for &kw in LEAN_KEYWORDS {
            used.insert(kw.to_string());
        }
        let mut alloc = |raw: &str| -> String {
            let base = san_ident(raw);
            if used.insert(base.clone()) {
                return base;
            }
            let mut idx = 1usize;
            loop {
                let cand = format!("{base}_{idx}");
                if used.insert(cand.clone()) {
                    return cand;
                }
                idx += 1;
            }
        };

        let mut sig_names = HashMap::new();
        for s in &m.signals {
            sig_names.insert(s.id, alloc(&s.name));
        }
        let mut mem_names = HashMap::new();
        for mem in &m.memories {
            mem_names.insert(mem.id, alloc(&format!("mem_{}", mem.name)));
        }

        let mut state_sigs = HashSet::new();
        for ff in &m.ffs {
            state_sigs.insert(resolve_signal_alias(m, ff.signal));
        }
        for s in &m.signals {
            if s.kind == SignalKind::AnyConst {
                state_sigs.insert(s.id);
            }
        }

        let mut comb_sigs = HashSet::new();
        for ca in &m.comb {
            if !state_sigs.contains(&ca.signal) {
                comb_sigs.insert(ca.signal);
            }
        }

        let mut input_sigs = HashSet::new();
        for s in &m.signals {
            if state_sigs.contains(&s.id) || comb_sigs.contains(&s.id) {
                continue;
            }
            if matches!(
                s.kind,
                SignalKind::Input | SignalKind::AnySeq | SignalKind::Wire | SignalKind::Output | SignalKind::Reg
            ) {
                input_sigs.insert(s.id);
            }
        }

        Self {
            sig_names,
            mem_names,
            state_sigs,
            input_sigs,
            comb_sigs,
        }
    }

    fn sig_ref(&self, m: &Module, sid: SignalId) -> String {
        let resolved = resolve_signal_alias(m, sid);
        let name = self
            .sig_names
            .get(&resolved)
            .cloned()
            .unwrap_or_else(|| format!("sig_{}", resolved.0));
        if self.state_sigs.contains(&resolved) {
            format!("s.{name}")
        } else if self.input_sigs.contains(&resolved) {
            format!("inp.{name}")
        } else {
            name
        }
    }
}

fn collect_postorder(m: &Module, root: ExprId, visited: &mut HashSet<ExprId>, order: &mut Vec<ExprId>) {
    if !visited.insert(root) {
        return;
    }
    match &m.expr(root).kind {
        ExprKind::Const(_) | ExprKind::Signal(_) => {}
        ExprKind::Not(a)
        | ExprKind::Neg(a)
        | ExprKind::RedAnd(a)
        | ExprKind::RedOr(a)
        | ExprKind::RedXor(a)
        | ExprKind::Slice { expr: a, .. }
        | ExprKind::Zext { expr: a, .. }
        | ExprKind::Sext { expr: a, .. }
        | ExprKind::MemRead { addr: a, .. } => {
            collect_postorder(m, *a, visited, order);
        }
        ExprKind::Add(a, b)
        | ExprKind::Sub(a, b)
        | ExprKind::Mul(a, b)
        | ExprKind::UDiv(a, b)
        | ExprKind::SDiv(a, b)
        | ExprKind::UMod(a, b)
        | ExprKind::SMod(a, b)
        | ExprKind::And(a, b)
        | ExprKind::Or(a, b)
        | ExprKind::Xor(a, b)
        | ExprKind::Shl(a, b)
        | ExprKind::Lshr(a, b)
        | ExprKind::Ashr(a, b)
        | ExprKind::Eq(a, b)
        | ExprKind::Ne(a, b)
        | ExprKind::Ult(a, b)
        | ExprKind::Ule(a, b)
        | ExprKind::Slt(a, b)
        | ExprKind::Sle(a, b) => {
            collect_postorder(m, *a, visited, order);
            collect_postorder(m, *b, visited, order);
        }
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            collect_postorder(m, *cond, visited, order);
            collect_postorder(m, *then_val, visited, order);
            collect_postorder(m, *else_val, visited, order);
        }
        ExprKind::Concat(parts) => {
            for &p in parts {
                collect_postorder(m, p, visited, order);
            }
        }
    }
    order.push(root);
}

fn emit_expr_dag(
    m: &Module,
    naming: &Naming,
    mem_vars: &HashMap<MemId, String>,
    root: ExprId,
    indent: &str,
    prefix: &str,
    out: &mut String,
) -> String {
    let mut visited = HashSet::new();
    let mut order = Vec::new();
    collect_postorder(m, root, &mut visited, &mut order);

    let mut bound: HashMap<ExprId, String> = HashMap::new();
    let get = |id: ExprId, bound: &HashMap<ExprId, String>| -> String {
        bound
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("0#{}", m.width(id)))
    };

    for &eid in &order {
        let w = m.width(eid);
        let rendered = match &m.expr(eid).kind {
            ExprKind::Const(c) => {
                bound.insert(eid, format_const_bits(c));
                continue;
            }
            ExprKind::Signal(sid) => {
                bound.insert(eid, naming.sig_ref(m, *sid));
                continue;
            }
            ExprKind::Not(a) => format!("(~~~{})", get(*a, &bound)),
            ExprKind::Neg(a) => format!("(-{})", get(*a, &bound)),
            ExprKind::RedAnd(a) => {
                let wa = m.width(*a);
                let sa = get(*a, &bound);
                format!("(if {sa} == BitVec.allOnes {wa} then 1#1 else 0#1)")
            }
            ExprKind::RedOr(a) => {
                let wa = m.width(*a);
                let sa = get(*a, &bound);
                format!("(if {sa} == 0#{wa} then 0#1 else 1#1)")
            }
            ExprKind::RedXor(a) => {
                let wa = m.width(*a);
                let sa = get(*a, &bound);
                if wa == 1 {
                    sa
                } else {
                    format!("(bvRedXor {sa})")
                }
            }
            ExprKind::Add(a, b) => format!("({} + {})", get(*a, &bound), get(*b, &bound)),
            ExprKind::Sub(a, b) => format!("({} - {})", get(*a, &bound), get(*b, &bound)),
            ExprKind::Mul(a, b) => format!("({} * {})", get(*a, &bound), get(*b, &bound)),
            ExprKind::UDiv(a, b) => format!("(bvUDiv {} {})", get(*a, &bound), get(*b, &bound)),
            ExprKind::UMod(a, b) => format!("(bvURem {} {})", get(*a, &bound), get(*b, &bound)),
            ExprKind::SDiv(a, b) => format!("(bvSDiv {} {})", get(*a, &bound), get(*b, &bound)),
            ExprKind::SMod(a, b) => format!("(bvSRem {} {})", get(*a, &bound), get(*b, &bound)),
            ExprKind::And(a, b) => format!("({} &&& {})", get(*a, &bound), get(*b, &bound)),
            ExprKind::Or(a, b) => format!("({} ||| {})", get(*a, &bound), get(*b, &bound)),
            ExprKind::Xor(a, b) => format!("({} ^^^ {})", get(*a, &bound), get(*b, &bound)),
            ExprKind::Shl(a, b) => format!("({} <<< ({}).toNat)", get(*a, &bound), get(*b, &bound)),
            ExprKind::Lshr(a, b) => format!("({} >>> ({}).toNat)", get(*a, &bound), get(*b, &bound)),
            ExprKind::Ashr(a, b) => {
                format!("(BitVec.sshiftRight {} ({}).toNat)", get(*a, &bound), get(*b, &bound))
            }
            ExprKind::Eq(a, b) => {
                format!("(if {} == {} then 1#1 else 0#1)", get(*a, &bound), get(*b, &bound))
            }
            ExprKind::Ne(a, b) => {
                format!("(if {} != {} then 1#1 else 0#1)", get(*a, &bound), get(*b, &bound))
            }
            ExprKind::Ult(a, b) => {
                format!("(if BitVec.ult {} {} then 1#1 else 0#1)", get(*a, &bound), get(*b, &bound))
            }
            ExprKind::Ule(a, b) => {
                format!("(if BitVec.ule {} {} then 1#1 else 0#1)", get(*a, &bound), get(*b, &bound))
            }
            ExprKind::Slt(a, b) => {
                format!("(if BitVec.slt {} {} then 1#1 else 0#1)", get(*a, &bound), get(*b, &bound))
            }
            ExprKind::Sle(a, b) => {
                format!("(if BitVec.sle {} {} then 1#1 else 0#1)", get(*a, &bound), get(*b, &bound))
            }
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => format!(
                "(if {} == 1#1 then {} else {})",
                get(*cond, &bound),
                get(*then_val, &bound),
                get(*else_val, &bound)
            ),
            ExprKind::Concat(parts) => {
                if parts.len() == 1 {
                    get(parts[0], &bound)
                } else {
                    let mut expr = get(parts[0], &bound);
                    for &p in &parts[1..] {
                        expr = format!("({expr} ++ {})", get(p, &bound));
                    }
                    format!("(({expr}).cast (by omega))")
                }
            }
            ExprKind::Slice { expr, hi, lo } => {
                let sw = *hi - *lo + 1;
                format!("(BitVec.extractLsb' {lo} {sw} {})", get(*expr, &bound))
            }
            ExprKind::Zext { expr, width } => {
                format!("(BitVec.zeroExtend {width} {})", get(*expr, &bound))
            }
            ExprKind::Sext { expr, width } => {
                format!("(BitVec.signExtend {width} {})", get(*expr, &bound))
            }
            ExprKind::MemRead { mem, addr } => {
                let mv = mem_vars
                    .get(mem)
                    .cloned()
                    .unwrap_or_else(|| format!("s.mem_{}", mem.0));
                let mem_aw = m.memories.get(mem.0).map(|mm| mm.addr_width).unwrap_or(1);
                let addr_s = get(*addr, &bound);
                let aw_in = m.width(*addr);
                let normalized = if aw_in == mem_aw {
                    addr_s
                } else if aw_in < mem_aw {
                    format!("(BitVec.zeroExtend {mem_aw} {addr_s})")
                } else {
                    format!("(BitVec.extractLsb' 0 {mem_aw} {addr_s})")
                };
                format!("({mv} {normalized})")
            }
        };

        let var = format!("{prefix}_{}", eid.0);
        let _ = writeln!(out, "{indent}let {var} : BitVec {w} := {rendered}");
        bound.insert(eid, var);
    }

    get(root, &bound)
}

fn emit_comb_and_mem_preamble(
    m: &Module,
    naming: &Naming,
    indent: &str,
    tag: &str,
    out: &mut String,
) -> HashMap<MemId, String> {
    let mut mem_vars: HashMap<MemId, String> = m
        .memories
        .iter()
        .map(|mm| {
            let name = naming
                .mem_names
                .get(&mm.id)
                .cloned()
                .unwrap_or_else(|| format!("mem_{}", mm.id.0));
            (mm.id, format!("s.{name}"))
        })
        .collect();

    // First apply combinational assignments in topological order.
    for (idx, ca) in m.comb.iter().enumerate() {
        if !naming.comb_sigs.contains(&ca.signal) {
            continue;
        }
        let cname = naming
            .sig_names
            .get(&ca.signal)
            .cloned()
            .unwrap_or_else(|| format!("c_{}", ca.signal.0));
        let w = m.signal(ca.signal).width;
        let rhs = emit_expr_dag(
            m,
            naming,
            &mem_vars,
            ca.value,
            indent,
            &format!("_e_{tag}_c{idx}"),
            out,
        );
        let _ = writeln!(out, "{indent}let {cname} : BitVec {w} := {rhs}");
    }

    // Apply combinational memory writes before reads/sequential updates if present (Fix I1).
    for (idx, mw) in m.comb_mem_writes.iter().enumerate() {
        let Some(mm) = m.memories.get(mw.mem.0) else {
            continue;
        };
        let prev_mem = mem_vars
            .get(&mw.mem)
            .cloned()
            .unwrap_or_else(|| format!("s.mem_{}", mw.mem.0));
        let en = emit_expr_dag(
            m,
            naming,
            &mem_vars,
            mw.enable,
            indent,
            &format!("_e_{tag}_cmw_en_{idx}"),
            out,
        );
        let addr_raw = emit_expr_dag(
            m,
            naming,
            &mem_vars,
            mw.addr,
            indent,
            &format!("_e_{tag}_cmw_ad_{idx}"),
            out,
        );
        let addr_w = m.width(mw.addr);
        let addr = if addr_w == mm.addr_width {
            addr_raw
        } else if addr_w < mm.addr_width {
            format!("(BitVec.zeroExtend {} {addr_raw})", mm.addr_width)
        } else {
            format!("(BitVec.extractLsb' 0 {} {addr_raw})", mm.addr_width)
        };
        let data_raw = emit_expr_dag(
            m,
            naming,
            &mem_vars,
            mw.data,
            indent,
            &format!("_e_{tag}_cmw_da_{idx}"),
            out,
        );
        let data_w = m.width(mw.data);
        let data = if data_w == mm.data_width {
            data_raw
        } else if data_w < mm.data_width {
            format!("(BitVec.zeroExtend {} {data_raw})", mm.data_width)
        } else {
            format!("(BitVec.extractLsb' 0 {} {data_raw})", mm.data_width)
        };
        let mvar = format!("_cmem_{idx}");
        let _ = writeln!(
            out,
            "{indent}let {mvar} : BitVec {} → BitVec {} := fun a => if {en} == 1#1 && a == {addr} then {data} else {prev_mem} a",
            mm.addr_width, mm.data_width
        );
        mem_vars.insert(mw.mem, mvar);
    }

    mem_vars
}

fn lower_dsl_bool_expr(
    e: &DslExpr,
    m: &Module,
    naming: &Naming,
    out_preamble: &mut String,
) -> Option<String> {
    fn go(e: &DslExpr, m: &Module, naming: &Naming) -> Option<String> {
        match &e.kind {
            DslExprKind::Bool(b) => Some(if *b { "true".into() } else { "false".into() }),
            DslExprKind::Int(n) => Some(format!("({n} != 0)")),
            DslExprKind::Ident(name) => {
                let &sid = m.signal_by_name.get(name)?;
                let rf = naming.sig_ref(m, sid);
                let w = m.signal(resolve_signal_alias(m, sid)).width;
                Some(format!("({rf} != 0#{w})"))
            }
            DslExprKind::Unary { op: UnOp::LogNot, expr } => {
                Some(format!("(!({}))", go(expr, m, naming)?))
            }
            DslExprKind::Binary { op, left, right } => match op {
                BinOp::LogAnd => Some(format!("({} ∧ {})", go(left, m, naming)?, go(right, m, naming)?)),
                BinOp::LogOr => Some(format!("({} ∨ {})", go(left, m, naming)?, go(right, m, naming)?)),
                BinOp::Implies => Some(format!("({} → {})", go(left, m, naming)?, go(right, m, naming)?)),
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let l = lower_dsl_val_expr(left, m, naming)?;
                    let r = lower_dsl_val_expr(right, m, naming)?;
                    Some(match op {
                        BinOp::Eq => format!("(({l}).toNat = ({r}).toNat)"),
                        BinOp::Ne => format!("(({l}).toNat ≠ ({r}).toNat)"),
                        BinOp::Lt => format!("(({l}).toNat < ({r}).toNat)"),
                        BinOp::Le => format!("(({l}).toNat ≤ ({r}).toNat)"),
                        BinOp::Gt => format!("(({l}).toNat > ({r}).toNat)"),
                        BinOp::Ge => format!("(({l}).toNat ≥ ({r}).toNat)"),
                        _ => unreachable!(),
                    })
                }
                _ => None,
            },
            _ => None,
        }
    }
    let _ = out_preamble;
    go(e, m, naming)
}

fn lower_dsl_val_expr(e: &DslExpr, m: &Module, naming: &Naming) -> Option<String> {
    match &e.kind {
        DslExprKind::Int(n) => Some(format!("BitVec.ofNat 64 {n}")),
        DslExprKind::Bool(b) => Some(if *b { "1#1".into() } else { "0#1".into() }),
        DslExprKind::SizedLit { width, bits, .. } => {
            Some(format_const_bits(&ConstBits::new(*width, bits)))
        }
        DslExprKind::Ident(name) => {
            let &sid = m.signal_by_name.get(name)?;
            Some(naming.sig_ref(m, sid))
        }
        DslExprKind::Call { name, args }
            if (name == "unsigned" || name == "signed") && args.len() == 1 =>
        {
            lower_dsl_val_expr(&args[0], m, naming)
        }
        _ => None,
    }
}

/// Emit a pure-kernel Lean 4 model directly from a **raw** `vf_ir::Module`
/// (BEFORE `clk2fflogic` and `async2sync`, after `resolve_signal_alias`).
pub fn emit_raw_module_to_lean(
    raw_module: &Module,
    contract: Option<&Contract>,
    opts: &LeanEmitOptions,
) -> Result<EmittedLean> {
    let mut m = raw_module.clone();
    // Resolve any clock/reset/ff signal aliases cleanly so multi-clock domains collapse to root signals.
    let resolved_ff_sigs: Vec<SignalId> =
        m.ffs.iter().map(|ff| resolve_signal_alias(&m, ff.signal)).collect();
    let resolved_ff_clks: Vec<Option<ClockSpec>> = m
        .ffs
        .iter()
        .map(|ff| {
            ff.clock.map(|c| ClockSpec {
                signal: resolve_signal_alias(&m, c.signal),
                edge: c.edge,
            })
        })
        .collect();
    let resolved_mw_clks: Vec<Option<ClockSpec>> = m
        .mem_writes
        .iter()
        .map(|mw| {
            mw.clock.map(|c| ClockSpec {
                signal: resolve_signal_alias(&m, c.signal),
                edge: c.edge,
            })
        })
        .collect();
    for ((ff, rs), rc) in m.ffs.iter_mut().zip(resolved_ff_sigs).zip(resolved_ff_clks) {
        ff.signal = rs;
        ff.clock = rc;
    }
    for (mw, rc) in m.mem_writes.iter_mut().zip(resolved_mw_clks) {
        mw.clock = rc;
    }
    let _ = m.topo_sort_comb();

    let rtl_hash = module_fingerprint(&m, "cert-rtl");
    let lean_mod = opts
        .module_name
        .clone()
        .unwrap_or_else(|| format!("VeloFormal.{}", san_ident(&m.name)));
    let ns = lean_mod.clone();

    let naming = Naming::new(&m);
    let mut out = String::new();
    let _ = writeln!(out, "/-");
    let _ = writeln!(out, "  Auto-generated by VeloFormal `vf-lean` (raw `vf-ir` lowering pre-`clk2fflogic`).");
    let _ = writeln!(out, "  module: {}", m.name);
    let _ = writeln!(out, "  rtl_hash: {rtl_hash}");
    if let Some(c) = contract {
        let _ = writeln!(out, "  contract: {}", c.name);
    }
    let _ = writeln!(out, "-/");
    let _ = writeln!(out);
    let _ = writeln!(out, "namespace {ns}");
    let _ = writeln!(out);
    let _ = writeln!(out, "/-- SMT-LIB `bvudiv` semantics (`x / 0 = allOnes`). -/");
    let _ = writeln!(
        out,
        "def bvUDiv {{w : Nat}} (a b : BitVec w) : BitVec w :=\n  if b == 0#w then BitVec.allOnes w else a / b\n"
    );
    let _ = writeln!(out, "/-- SMT-LIB `bvurem` semantics (`x mod 0 = x`). -/");
    let _ = writeln!(
        out,
        "def bvURem {{w : Nat}} (a b : BitVec w) : BitVec w :=\n  if b == 0#w then a else a % b\n"
    );
    let _ = writeln!(
        out,
        "/-- SMT-LIB `bvsdiv` semantics matching `vf_smt::aiger` / `smt2`. -/\ndef bvSDiv {{w : Nat}} (a b : BitVec w) : BitVec w :=\n  if b == 0#w then (if a.msb then 1#w else BitVec.allOnes w) else BitVec.sdiv a b\n"
    );
    let _ = writeln!(
        out,
        "/-- SMT-LIB `bvsrem` semantics matching `vf_smt::aiger` / `smt2`. -/\ndef bvSRem {{w : Nat}} (a b : BitVec w) : BitVec w :=\n  if b == 0#w then a else BitVec.srem a b\n"
    );
    let _ = writeln!(
        out,
        "/-- XOR reduction over all bits of `a`. -/\ndef bvRedXor {{w : Nat}} (a : BitVec w) : BitVec 1 :=\n  if (List.range w).foldl (fun acc i => xor acc (a.getLsbD i)) false then 1#1 else 0#1\n"
    );

    // State structure
    let mut state_sigs_sorted: Vec<SignalId> = naming.state_sigs.iter().copied().collect();
    state_sigs_sorted.sort_by_key(|s| s.0);
    let mut input_sigs_sorted: Vec<SignalId> = naming.input_sigs.iter().copied().collect();
    input_sigs_sorted.sort_by_key(|s| s.0);

    let mut state_fields = Vec::new();
    let _ = writeln!(out, "structure State where");
    if state_sigs_sorted.is_empty() && m.memories.is_empty() {
        let _ = writeln!(out, "  dummy : Unit := ()");
    } else {
        for &sid in &state_sigs_sorted {
            let s = m.signal(sid);
            let fnm = naming.sig_names[&sid].clone();
            state_fields.push(fnm.clone());
            let _ = writeln!(out, "  {fnm} : BitVec {}", s.width);
        }
        for mm in &m.memories {
            let mnm = naming.mem_names[&mm.id].clone();
            state_fields.push(mnm.clone());
            let _ = writeln!(
                out,
                "  {mnm} : BitVec {} → BitVec {}",
                mm.addr_width, mm.data_width
            );
        }
    }
    let _ = writeln!(out);

    let mut input_fields = Vec::new();
    let _ = writeln!(out, "structure Inputs where");
    if input_sigs_sorted.is_empty() {
        let _ = writeln!(out, "  dummy : Unit := ()");
    } else {
        for &sid in &input_sigs_sorted {
            let s = m.signal(sid);
            let fnm = naming.sig_names[&sid].clone();
            input_fields.push(fnm.clone());
            let _ = writeln!(out, "  {fnm} : BitVec {}", s.width);
        }
    }
    let _ = writeln!(out);

    // Initial predicate: constrain ONLY registers with explicit `init` (`None` remains unconstrained — Fix S3).
    let mut init_clauses = Vec::new();
    let mut ff_init_map: HashMap<SignalId, ConstBits> = HashMap::new();
    for ff in &m.ffs {
        if let Some(cb) = &ff.init {
            ff_init_map.insert(ff.signal, cb.clone());
        }
    }
    for &sid in &state_sigs_sorted {
        let s = m.signal(sid);
        if s.kind == SignalKind::AnyConst {
            continue;
        }
        if let Some(cb) = ff_init_map.get(&sid).or(s.init.as_ref()) {
            let fnm = &naming.sig_names[&sid];
            init_clauses.push(format!("s.{fnm} = {}", format_const_bits(cb)));
        }
    }
    for mm in &m.memories {
        let mnm = &naming.mem_names[&mm.id];
        for (addr, cb) in &mm.init {
            init_clauses.push(format!(
                "s.{mnm} {}#{} = {}",
                addr,
                mm.addr_width,
                format_const_bits(cb)
            ));
        }
    }
    let _ = writeln!(out, "/-- Initial state predicate (registers without explicit `init` stay unconstrained). -/");
    if init_clauses.is_empty() {
        let _ = writeln!(out, "def initPred (_s : State) : Prop := True\n");
    } else {
        let _ = writeln!(
            out,
            "def initPred (s : State) : Prop :=\n  {}\n",
            init_clauses.join(" ∧\n  ")
        );
    }

    // Next-state transition function
    let _ = writeln!(out, "def next (s : State) (inp : Inputs) : State :=");
    let mem_vars = emit_comb_and_mem_preamble(&m, &naming, "  ", "nx", &mut out);

    let mut ff_map: HashMap<SignalId, &vf_ir::Ff> = HashMap::new();
    for ff in &m.ffs {
        ff_map.insert(ff.signal, ff);
    }
    let mut reg_next_exprs = Vec::new();
    for &sid in &state_sigs_sorted {
        let fnm = naming.sig_names[&sid].clone();
        if let Some(ff) = ff_map.get(&sid) {
            let rhs = emit_expr_dag(&m, &naming, &mem_vars, ff.next, "  ", &format!("_nx_{fnm}"), &mut out);
            let final_rhs = if let Some(ar) = &ff.async_reset {
                let ar_c = emit_expr_dag(&m, &naming, &mem_vars, ar.cond, "  ", &format!("_arc_{fnm}"), &mut out);
                let ar_v = emit_expr_dag(&m, &naming, &mem_vars, ar.reset_val, "  ", &format!("_arv_{fnm}"), &mut out);
                format!("(if {ar_c} == 1#1 then {ar_v} else {rhs})")
            } else {
                rhs
            };
            reg_next_exprs.push((fnm, final_rhs));
        } else {
            // AnyConst preserves its initial symbolic value across all cycles.
            reg_next_exprs.push((fnm.clone(), format!("s.{fnm}")));
        }
    }

    let mut seq_mem_vars = mem_vars;
    for (idx, mw) in m.mem_writes.iter().enumerate() {
        let Some(mm) = m.memories.get(mw.mem.0) else {
            continue;
        };
        let prev_mem = seq_mem_vars
            .get(&mw.mem)
            .cloned()
            .unwrap_or_else(|| format!("s.mem_{}", mw.mem.0));
        let en = emit_expr_dag(&m, &naming, &seq_mem_vars, mw.enable, "  ", &format!("_smw_en_{idx}"), &mut out);
        let addr_raw = emit_expr_dag(&m, &naming, &seq_mem_vars, mw.addr, "  ", &format!("_smw_ad_{idx}"), &mut out);
        let addr_w = m.width(mw.addr);
        let addr = if addr_w == mm.addr_width {
            addr_raw
        } else if addr_w < mm.addr_width {
            format!("(BitVec.zeroExtend {} {addr_raw})", mm.addr_width)
        } else {
            format!("(BitVec.extractLsb' 0 {} {addr_raw})", mm.addr_width)
        };
        let data_raw = emit_expr_dag(&m, &naming, &seq_mem_vars, mw.data, "  ", &format!("_smw_da_{idx}"), &mut out);
        let data_w = m.width(mw.data);
        let data = if data_w == mm.data_width {
            data_raw
        } else if data_w < mm.data_width {
            format!("(BitVec.zeroExtend {} {data_raw})", mm.data_width)
        } else {
            format!("(BitVec.extractLsb' 0 {} {data_raw})", mm.data_width)
        };
        let mvar = format!("_smem_{idx}");
        let _ = writeln!(
            out,
            "  let {mvar} : BitVec {} → BitVec {} := fun a => if {en} == 1#1 && a == {addr} then {data} else {prev_mem} a",
            mm.addr_width, mm.data_width
        );
        seq_mem_vars.insert(mw.mem, mvar);
    }

    let _ = writeln!(out, "  {{");
    if state_sigs_sorted.is_empty() && m.memories.is_empty() {
        let _ = writeln!(out, "    dummy := ()");
    } else {
        for (fnm, rhs) in reg_next_exprs {
            let _ = writeln!(out, "    {fnm} := {rhs}");
        }
        for mm in &m.memories {
            let mnm = &naming.mem_names[&mm.id];
            let rhs = seq_mem_vars
                .get(&mm.id)
                .cloned()
                .unwrap_or_else(|| format!("s.{mnm}"));
            let _ = writeln!(out, "    {mnm} := {rhs}");
        }
    }
    let _ = writeln!(out, "  }}\n");

    // Emit combinational `Outputs` view (applying async reset on directly-backed output FFs).
    let mut output_sigs_sorted: Vec<SignalId> = m
        .signals
        .iter()
        .filter(|s| s.kind == SignalKind::Output)
        .map(|s| s.id)
        .collect();
    output_sigs_sorted.sort_by_key(|s| s.0);
    let mut used_out_names = HashSet::new();
    let mut out_fields: Vec<(SignalId, String, u32)> = Vec::new();
    for sid in output_sigs_sorted {
        let base = san_ident(&m.signal(sid).name);
        let mut nm = base.clone();
        let mut idx = 1usize;
        while !used_out_names.insert(nm.clone()) {
            nm = format!("{base}_{idx}");
            idx += 1;
        }
        out_fields.push((sid, nm, m.signal(sid).width));
    }

    let _ = writeln!(out, "structure Outputs where");
    if out_fields.is_empty() {
        let _ = writeln!(out, "  dummy : Unit := ()");
    } else {
        for (_, nm, w) in &out_fields {
            let _ = writeln!(out, "  {nm} : BitVec {w}");
        }
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "def outputs (s : State) (inp : Inputs) : Outputs :=");
    let out_mv = emit_comb_and_mem_preamble(&m, &naming, "  ", "out", &mut out);
    let mut out_assigns = Vec::new();
    for (sid, nm, _) in &out_fields {
        let root_sid = resolve_signal_alias(&m, *sid);
        let base_expr = naming.sig_ref(&m, *sid);
        let final_val = if let Some(ff) = ff_map.get(&root_sid) {
            if let Some(ar) = &ff.async_reset {
                let ar_c = emit_expr_dag(&m, &naming, &out_mv, ar.cond, "  ", &format!("_oarc_{nm}"), &mut out);
                let ar_v = emit_expr_dag(&m, &naming, &out_mv, ar.reset_val, "  ", &format!("_oarv_{nm}"), &mut out);
                format!("(if {ar_c} == 1#1 then {ar_v} else {base_expr})")
            } else {
                base_expr
            }
        } else {
            base_expr
        };
        out_assigns.push((nm.clone(), final_val));
    }
    let _ = writeln!(out, "  {{");
    if out_assigns.is_empty() {
        let _ = writeln!(out, "    dummy := ()");
    } else {
        for (nm, val) in out_assigns {
            let _ = writeln!(out, "    {nm} := {val}");
        }
    }
    let _ = writeln!(out, "  }}\n");

    // Emit explicit per-clock / per-edge transition function `stepDomain` preserving posedge/negedge separation.
    let mut domains: Vec<Option<ClockSpec>> = Vec::new();
    for ff in &m.ffs {
        if !domains.contains(&ff.clock) {
            domains.push(ff.clock);
        }
    }
    for mw in &m.mem_writes {
        if !domains.contains(&mw.clock) {
            domains.push(mw.clock);
        }
    }
    if domains.is_empty() {
        domains.push(None);
    }
    domains.sort_by_key(|c| match c {
        None => (0u8, 0u8, String::new()),
        Some(cs) => {
            let e = match cs.edge {
                ClockEdge::PosEdge => 0u8,
                ClockEdge::NegEdge => 1u8,
            };
            (1u8, e, m.signal(cs.signal).name.clone())
        }
    });
    let mut used_ctors = HashSet::new();
    let mut domain_ctors: Vec<(Option<ClockSpec>, String)> = Vec::new();
    for d in domains {
        let base = match d {
            None => "global".to_string(),
            Some(ClockSpec { signal, edge: ClockEdge::PosEdge }) => {
                san_ident(&format!("posedge_{}", m.signal(signal).name))
            }
            Some(ClockSpec { signal, edge: ClockEdge::NegEdge }) => {
                san_ident(&format!("negedge_{}", m.signal(signal).name))
            }
        };
        let mut ctor = base.clone();
        let mut idx = 1usize;
        while !used_ctors.insert(ctor.clone()) {
            ctor = format!("{base}_{idx}");
            idx += 1;
        }
        domain_ctors.push((d, ctor));
    }

    let _ = writeln!(out, "inductive ClockTick where");
    for (_, ctor) in &domain_ctors {
        let _ = writeln!(out, "  | {ctor}");
    }
    let _ = writeln!(out, "  deriving DecidableEq, Repr\n");

    let _ = writeln!(out, "def stepDomain (tick : ClockTick) (s : State) (inp : Inputs) : State :=");
    let sd_comb_mv = emit_comb_and_mem_preamble(&m, &naming, "  ", "sd", &mut out);
    let _ = writeln!(out, "  match tick with");
    for (dom_idx, (dom_clk, ctor)) in domain_ctors.iter().enumerate() {
        let _ = writeln!(out, "  | .{ctor} =>");
        let mut dom_reg_exprs = Vec::new();
        for &sid in &state_sigs_sorted {
            let fnm = naming.sig_names[&sid].clone();
            if let Some(ff) = ff_map.get(&sid) {
                if ff.clock == *dom_clk {
                    let rhs = emit_expr_dag(
                        &m,
                        &naming,
                        &sd_comb_mv,
                        ff.next,
                        "    ",
                        &format!("_d{dom_idx}_nx_{fnm}"),
                        &mut out,
                    );
                    let final_rhs = if let Some(ar) = &ff.async_reset {
                        let ar_c = emit_expr_dag(
                            &m,
                            &naming,
                            &sd_comb_mv,
                            ar.cond,
                            "    ",
                            &format!("_d{dom_idx}_arc_{fnm}"),
                            &mut out,
                        );
                        let ar_v = emit_expr_dag(
                            &m,
                            &naming,
                            &sd_comb_mv,
                            ar.reset_val,
                            "    ",
                            &format!("_d{dom_idx}_arv_{fnm}"),
                            &mut out,
                        );
                        format!("(if {ar_c} == 1#1 then {ar_v} else {rhs})")
                    } else {
                        rhs
                    };
                    dom_reg_exprs.push((fnm, final_rhs));
                } else {
                    dom_reg_exprs.push((fnm.clone(), format!("s.{fnm}")));
                }
            } else {
                dom_reg_exprs.push((fnm.clone(), format!("s.{fnm}")));
            }
        }
        let mut dom_mem_vars = sd_comb_mv.clone();
        for (idx, mw) in m.mem_writes.iter().enumerate() {
            if mw.clock != *dom_clk {
                continue;
            }
            let Some(mm) = m.memories.get(mw.mem.0) else {
                continue;
            };
            let prev_mem = dom_mem_vars
                .get(&mw.mem)
                .cloned()
                .unwrap_or_else(|| format!("s.mem_{}", mw.mem.0));
            let en = emit_expr_dag(
                &m,
                &naming,
                &dom_mem_vars,
                mw.enable,
                "    ",
                &format!("_d{dom_idx}_mw_en_{idx}"),
                &mut out,
            );
            let addr_raw = emit_expr_dag(
                &m,
                &naming,
                &dom_mem_vars,
                mw.addr,
                "    ",
                &format!("_d{dom_idx}_mw_ad_{idx}"),
                &mut out,
            );
            let addr_w = m.width(mw.addr);
            let addr = if addr_w == mm.addr_width {
                addr_raw
            } else if addr_w < mm.addr_width {
                format!("(BitVec.zeroExtend {} {addr_raw})", mm.addr_width)
            } else {
                format!("(BitVec.extractLsb' 0 {} {addr_raw})", mm.addr_width)
            };
            let data_raw = emit_expr_dag(
                &m,
                &naming,
                &dom_mem_vars,
                mw.data,
                "    ",
                &format!("_d{dom_idx}_mw_da_{idx}"),
                &mut out,
            );
            let data_w = m.width(mw.data);
            let data = if data_w == mm.data_width {
                data_raw
            } else if data_w < mm.data_width {
                format!("(BitVec.zeroExtend {} {data_raw})", mm.data_width)
            } else {
                format!("(BitVec.extractLsb' 0 {} {data_raw})", mm.data_width)
            };
            let mvar = format!("_d{dom_idx}_smem_{idx}");
            let _ = writeln!(
                out,
                "    let {mvar} : BitVec {} → BitVec {} := fun a => if {en} == 1#1 && a == {addr} then {data} else {prev_mem} a",
                mm.addr_width, mm.data_width
            );
            dom_mem_vars.insert(mw.mem, mvar);
        }
        let _ = writeln!(out, "    {{");
        if state_sigs_sorted.is_empty() && m.memories.is_empty() {
            let _ = writeln!(out, "      dummy := ()");
        } else {
            for (fnm, rhs) in dom_reg_exprs {
                let _ = writeln!(out, "      {fnm} := {rhs}");
            }
            for mm in &m.memories {
                let mnm = &naming.mem_names[&mm.id];
                let rhs = dom_mem_vars
                    .get(&mm.id)
                    .cloned()
                    .unwrap_or_else(|| format!("s.{mnm}"));
                let _ = writeln!(out, "      {mnm} := {rhs}");
            }
        }
        let _ = writeln!(out, "    }}");
    }
    let _ = writeln!(out);

    let mut property_names = Vec::new();
    let mut bound_theorems = Vec::new();

    if opts.include_properties {
        for (idx, prop) in m.properties.iter().enumerate() {
            let pname = san_ident(&format!("prop_{}_{idx}", prop.name));
            property_names.push(pname.clone());
            let _ = writeln!(out, "def {pname} (s : State) (inp : Inputs) : Prop :=");
            let pmv = emit_comb_and_mem_preamble(&m, &naming, "  ", &format!("p{idx}"), &mut out);
            let cond = emit_expr_dag(&m, &naming, &pmv, prop.cond, "  ", &format!("_pc{idx}"), &mut out);
            let en = emit_expr_dag(&m, &naming, &pmv, prop.en, "  ", &format!("_pe{idx}"), &mut out);
            let _ = writeln!(out, "  {en} == 1#1 → {cond} == 1#1\n");
        }

        if let Some(c) = contract {
            for r in &c.requires {
                if let Some(pred) = lower_dsl_bool_expr(&r.expr, &m, &naming, &mut out) {
                    let pname = san_ident(&format!("req_{}", r.label));
                    property_names.push(pname.clone());
                    let _ = writeln!(out, "def {pname} (s : State) (inp : Inputs) : Prop :=");
                    let _ = emit_comb_and_mem_preamble(&m, &naming, "  ", &pname, &mut out);
                    let _ = writeln!(out, "  {pred}\n");
                }
            }
            for inv in c.invariants.iter().chain(c.lemmas.iter()) {
                if let Some(pred) = lower_dsl_bool_expr(&inv.expr, &m, &naming, &mut out) {
                    let pname = san_ident(&format!("inv_{}", inv.label));
                    property_names.push(pname.clone());
                    let _ = writeln!(out, "def {pname} (s : State) (inp : Inputs) : Prop :=");
                    let _ = emit_comb_and_mem_preamble(&m, &naming, "  ", &pname, &mut out);
                    let _ = writeln!(out, "  {pred}\n");
                }
            }
            for lp in &c.lean_proofs {
                bound_theorems.push(lp.theorem.clone());
                let _ = writeln!(
                    out,
                    "/-- Bound Cameo/VFC Lean theorem `{}` ({:?}). -/",
                    lp.theorem, lp.prop_ref
                );
                let _ = writeln!(
                    out,
                    "def binding_{} : String := \"{}\"\n",
                    san_ident(&lp.label),
                    lp.theorem
                );
            }
        }
    }

    let _ = writeln!(out, "end {ns}");

    Ok(EmittedLean {
        lean_source: out,
        lean_module_name: lean_mod,
        rtl_hash,
        state_fields,
        input_fields,
        property_names,
        bound_theorems,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vf_ir::CombAssign;

    #[test]
    fn emits_raw_ir_with_div_zero_unconstrained_init_and_anyconst() {
        let mut m = Module::new("div_ac");
        let clk_a = m.add_signal("clk_a", 1, false, SignalKind::Input);
        m.signal_mut(clk_a).is_clock = true;
        let clk_b = m.add_signal("clk_b", 1, false, SignalKind::Input);
        m.signal_mut(clk_b).is_clock = true;
        let ac = m.add_signal("ac_param", 8, false, SignalKind::AnyConst);
        let q = m.add_signal("q", 8, false, SignalKind::Reg);
        let d = m.add_signal("denom", 8, false, SignalKind::Input);
        let w = m.add_signal("w_quot", 8, false, SignalKind::Wire);

        let e_ac = m.sig_expr(ac);
        let e_d = m.sig_expr(d);
        let q_expr = m.intern(8, ExprKind::UDiv(e_ac, e_d));
        let sq_expr = m.intern(8, ExprKind::SMod(e_ac, e_d));
        let sum = m.intern(8, ExprKind::Add(q_expr, sq_expr));
        m.comb.push(CombAssign {
            signal: w,
            value: sum,
        });
        let e_w = m.sig_expr(w);
        m.ffs.push(vf_ir::Ff {
            signal: q,
            next: e_w,
            init: None, // must stay unconstrained in initPred!
            clock: Some(vf_ir::ClockSpec {
                signal: clk_a,
                edge: vf_ir::ClockEdge::PosEdge,
            }),
            async_reset: None,
        });

        let em = emit_raw_module_to_lean(&m, None, &LeanEmitOptions::default()).unwrap();
        assert!(em.lean_source.contains("ac_param : BitVec 8"));
        assert!(em.lean_source.contains("ac_param := s.ac_param"));
        assert!(em.lean_source.contains("bvUDiv"));
        assert!(em.lean_source.contains("bvSRem"));
        assert!(
            em.lean_source.contains("def initPred (_s : State) : Prop := True"),
            "FF with init=None must remain unconstrained:\n{}",
            em.lean_source
        );
    }

    #[test]
    fn emits_multiclock_step_domain_and_outputs() {
        let mut m = Module::new("dual_edge_mux");
        let clk_a = m.add_signal("clk_a", 1, false, SignalKind::Input);
        m.signal_mut(clk_a).is_clock = true;
        let d_in = m.add_signal("d_in", 1, false, SignalKind::Input);
        let q_pos = m.add_signal("q_pos", 1, false, SignalKind::Reg);
        let q_neg = m.add_signal("q_neg", 1, false, SignalKind::Reg);
        let q_out = m.add_signal("q_out", 1, false, SignalKind::Output);
        let e_d = m.sig_expr(d_in);
        let e_qp = m.sig_expr(q_pos);
        let e_qn = m.sig_expr(q_neg);
        m.ffs.push(vf_ir::Ff {
            signal: q_pos,
            next: e_d,
            init: Some(ConstBits::zero(1)),
            clock: Some(ClockSpec {
                signal: clk_a,
                edge: ClockEdge::PosEdge,
            }),
            async_reset: None,
        });
        m.ffs.push(vf_ir::Ff {
            signal: q_neg,
            next: e_qp,
            init: Some(ConstBits::zero(1)),
            clock: Some(ClockSpec {
                signal: clk_a,
                edge: ClockEdge::NegEdge,
            }),
            async_reset: None,
        });
        m.comb.push(CombAssign {
            signal: q_out,
            value: e_qn,
        });

        let em = emit_raw_module_to_lean(&m, None, &LeanEmitOptions::default()).unwrap();
        assert!(em.lean_source.contains("inductive ClockTick where"));
        assert!(em.lean_source.contains("| posedge_clk_a"));
        assert!(em.lean_source.contains("| negedge_clk_a"));
        assert!(em.lean_source.contains("def stepDomain (tick : ClockTick)"));
        assert!(em.lean_source.contains("structure Outputs where"));
        assert!(em.lean_source.contains("def outputs (s : State) (inp : Inputs) : Outputs"));
    }
}
