use std::collections::HashMap;
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use vf_ir::{ConstBits, ExprId, ExprKind, MemId, Module, PropertyKind, SignalId, SignalKind};

static QUERY_TAG_COUNTER: AtomicU64 = AtomicU64::new(0);

fn next_query_tag() -> u64 {
    QUERY_TAG_COUNTER.fetch_add(1, Ordering::Relaxed)
}

pub fn sig_name(id: SignalId, step: usize) -> String {
    format!("s{}_t{}", id.0, step)
}

pub fn mem_name(id: MemId, step: usize) -> String {
    format!("m{}_t{}", id.0, step)
}

pub fn smt_const(c: &ConstBits) -> String {
    format!("#b{}", c.bits)
}

fn has_live_memories(m: &Module) -> bool {
    if m.memories.is_empty() {
        return false;
    }
    !m.mem_writes.is_empty()
        || !m.comb_mem_writes.is_empty()
        || m.exprs
            .iter()
            .any(|e| matches!(e.kind, ExprKind::MemRead { .. }))
}

fn live_mem_set(m: &Module) -> std::collections::HashSet<MemId> {
    let mut live = std::collections::HashSet::new();
    for mw in m.mem_writes.iter().chain(m.comb_mem_writes.iter()) {
        live.insert(mw.mem);
    }
    for e in &m.exprs {
        if let ExprKind::MemRead { mem, .. } = e.kind {
            live.insert(mem);
        }
    }
    live
}

pub fn header(m: &Module) -> String {
    let logic = if !has_live_memories(m) {
        "QF_BV"
    } else {
        "QF_ABV"
    };
    format!("(set-option :produce-models true)\n(set-logic {logic})\n")
}

/// Per-step Tseitin DAG cache shared across `encode_step_cached`, `encode_assumes_cached`,
/// `encode_asserts_hold_cached`, `encode_assert_failure_cached`, and `encode_cover_hit_cached`
/// to eliminate O(P * N) redundant subexpression emission within the same cycle.
#[derive(Debug, Clone)]
pub struct StepCache {
    pub step: usize,
    pub tag: String,
    pub names: HashMap<ExprId, String>,
}

impl StepCache {
    pub fn new(step: usize) -> Self {
        Self {
            step,
            tag: format!("s{step}_{}", next_query_tag()),
            names: HashMap::new(),
        }
    }
}

/// Emit SMT-LIB2 declarations and constraints for a single unrolled time step `step`.
/// Uses O(N) Tseitin DAG-shared auxiliary constants (`declare-fun` + `assert (= ...)`) to avoid
/// exponential formula blowup on large datapaths and preserve sharing in incremental SMT solvers.
pub fn encode_step(
    m: &Module,
    step: usize,
    apply_init: bool,
    trans_from: Option<usize>,
) -> String {
    let mut cache = StepCache::new(step);
    encode_step_cached(m, step, apply_init, trans_from, &mut cache, None)
}

/// Cached variant of [`encode_step`] that populates `cur_cache` (for `step`) and optionally
/// reuses `prev_cache` (for `trans_from`), avoiding duplicate Tseitin definitions across
/// combinational logic, transitions, assumptions, and assertions.
pub fn encode_step_cached(
    m: &Module,
    step: usize,
    apply_init: bool,
    trans_from: Option<usize>,
    cur_cache: &mut StepCache,
    prev_cache_opt: Option<&mut StepCache>,
) -> String {
    let mut out = String::new();
    let live_mems = live_mem_set(m);

    // 1. Declare all signal variables for this step.
    for s in &m.signals {
        let _ = writeln!(
            out,
            "(declare-fun {} () (_ BitVec {}))",
            sig_name(s.id, step),
            s.width
        );
    }

    // 2. Declare live memory arrays for this step.
    for mem in &m.memories {
        if !live_mems.contains(&mem.id) {
            continue;
        }
        let _ = writeln!(
            out,
            "(declare-fun {} () (Array (_ BitVec {}) (_ BitVec {})))",
            mem_name(mem.id, step),
            mem.addr_width,
            mem.data_width
        );
    }

    // 3. Emit DAG-shared subexpressions for combinational assignments at `step`.
    for ca in &m.comb {
        let rhs = emit_expr_dag(
            m,
            ca.value,
            step,
            &cur_cache.tag,
            &mut cur_cache.names,
            &mut out,
        );
        let _ = writeln!(out, "(assert (= {} {rhs}))", sig_name(ca.signal, step));
    }
    let mut has_cwrites: std::collections::HashSet<MemId> = std::collections::HashSet::new();
    for mem in &m.memories {
        if !live_mems.contains(&mem.id) {
            continue;
        }
        let cwrites: Vec<&vf_ir::MemWrite> = m
            .comb_mem_writes
            .iter()
            .filter(|w| w.mem == mem.id)
            .collect();
        if !cwrites.is_empty() {
            has_cwrites.insert(mem.id);
            let base = format!("m{}_cbase_t{step}", mem.id.0);
            let _ = writeln!(
                out,
                "(declare-fun {base} () (Array (_ BitVec {}) (_ BitVec {})))",
                mem.addr_width, mem.data_width
            );
            let mut cur = base;
            for (wi, mw) in cwrites.iter().enumerate() {
                let addr = emit_expr_dag(
                    m,
                    mw.addr,
                    step,
                    &cur_cache.tag,
                    &mut cur_cache.names,
                    &mut out,
                );
                let data = emit_expr_dag(
                    m,
                    mw.data,
                    step,
                    &cur_cache.tag,
                    &mut cur_cache.names,
                    &mut out,
                );
                let en = emit_expr_dag(
                    m,
                    mw.enable,
                    step,
                    &cur_cache.tag,
                    &mut cur_cache.names,
                    &mut out,
                );
                let next_arr = format!("m{}_cw{wi}_t{step}", mem.id.0);
                let _ = writeln!(
                    out,
                    "(declare-fun {next_arr} () (Array (_ BitVec {}) (_ BitVec {})))",
                    mem.addr_width, mem.data_width
                );
                let _ = writeln!(
                    out,
                    "(assert (= {next_arr} (ite (= {en} #b1) (store {cur} {addr} {data}) {cur})))"
                );
                cur = next_arr;
            }
            let _ = writeln!(out, "(assert (= {} {cur}))", mem_name(mem.id, step));
        }
    }

    // 4. Initial state constraints.
    if apply_init {
        for ff in &m.ffs {
            if let Some(init) = &ff.init {
                let w = m.signal(ff.signal).width;
                let init_w = if init.width == w {
                    init.clone()
                } else {
                    init.resize_zext(w)
                };
                let _ = writeln!(
                    out,
                    "(assert (= {} {}))",
                    sig_name(ff.signal, step),
                    smt_const(&init_w)
                );
            }
        }
        for mem in &m.memories {
            if !live_mems.contains(&mem.id) {
                continue;
            }
            // If combinational writes also exist on this memory, apply `mem.init` to the pre-write
            // base array so step-0 combinational writes override rather than contradict `mem.init`.
            let init_target = if has_cwrites.contains(&mem.id) {
                format!("m{}_cbase_t{step}", mem.id.0)
            } else {
                mem_name(mem.id, step)
            };
            for (addr, val) in &mem.init {
                let addr_bits = ConstBits::from_u64(mem.addr_width, *addr as u64);
                let val_w = if val.width == mem.data_width {
                    val.clone()
                } else {
                    val.resize_zext(mem.data_width)
                };
                let _ = writeln!(
                    out,
                    "(assert (= (select {init_target} {}) {}))",
                    smt_const(&addr_bits),
                    smt_const(&val_w)
                );
            }
        }
    }

    // 5. State transitions from `prev -> step`.
    if let Some(prev) = trans_from {
        // AnyConst signals stay constant across cycles.
        for s in &m.signals {
            if s.kind == SignalKind::AnyConst {
                let _ = writeln!(
                    out,
                    "(assert (= {} {}))",
                    sig_name(s.id, step),
                    sig_name(s.id, prev)
                );
            }
        }

        // Flip-flop transitions (evaluated in `prev` frame with DAG sharing!).
        let mut owned_prev;
        let prev_cache = match prev_cache_opt {
            Some(c) => c,
            None => {
                owned_prev = StepCache {
                    step: prev,
                    tag: format!("n{step}_{}", next_query_tag()),
                    names: HashMap::new(),
                };
                &mut owned_prev
            }
        };
        for ff in &m.ffs {
            let next_expr = emit_expr_dag(
                m,
                ff.next,
                prev,
                &prev_cache.tag,
                &mut prev_cache.names,
                &mut out,
            );
            let _ = writeln!(
                out,
                "(assert (= {} {next_expr}))",
                sig_name(ff.signal, step)
            );
        }

        // Memory transitions (apply all writes to each sequential memory in `prev` frame).
        // Bind each write step to a named `define-fun` to avoid O(2^N) exponential
        // term blowup when a memory has many conditional writes in one cycle (e.g. SHA-256 W-mem).
        for mem in &m.memories {
            if !live_mems.contains(&mem.id) {
                continue;
            }
            let seq_writes: Vec<&vf_ir::MemWrite> =
                m.mem_writes.iter().filter(|w| w.mem == mem.id).collect();
            let is_comb_mem = has_cwrites.contains(&mem.id);
            if is_comb_mem && seq_writes.is_empty() {
                continue;
            }
            let sort = format!(
                "(Array (_ BitVec {}) (_ BitVec {}))",
                mem.addr_width, mem.data_width
            );
            let mut cur = mem_name(mem.id, prev);
            for (wi, mw) in seq_writes.iter().enumerate() {
                let addr = emit_expr_dag(
                    m,
                    mw.addr,
                    prev,
                    &prev_cache.tag,
                    &mut prev_cache.names,
                    &mut out,
                );
                let data = emit_expr_dag(
                    m,
                    mw.data,
                    prev,
                    &prev_cache.tag,
                    &mut prev_cache.names,
                    &mut out,
                );
                let en = emit_expr_dag(
                    m,
                    mw.enable,
                    prev,
                    &prev_cache.tag,
                    &mut prev_cache.names,
                    &mut out,
                );
                let next_m = format!("m{}_w{}_s{}", mem.id.0, wi, step);
                let _ = writeln!(
                    out,
                    "(define-fun {next_m} () {sort} (ite (= {en} #b1) (store {cur} {addr} {data}) {cur}))"
                );
                cur = next_m;
            }
            let target = if is_comb_mem {
                format!("m{}_cbase_t{step}", mem.id.0)
            } else {
                mem_name(mem.id, step)
            };
            let _ = writeln!(out, "(assert (= {target} {cur}))");
        }
    }

    out
}

/// Emit guarded initial-state constraints for memories (used in k-induction when `$initstate == 1`).
pub fn encode_mem_init_guarded(m: &Module, step: usize, guard_smt: &str) -> String {
    let mut out = String::new();
    let live_mems = live_mem_set(m);
    for mem in &m.memories {
        if !live_mems.contains(&mem.id) || mem.init.is_empty() {
            continue;
        }
        let has_cw = m.comb_mem_writes.iter().any(|w| w.mem == mem.id);
        let init_target = if has_cw {
            format!("m{}_cbase_t{step}", mem.id.0)
        } else {
            mem_name(mem.id, step)
        };
        for (addr, val) in &mem.init {
            let addr_bits = ConstBits::from_u64(mem.addr_width, *addr as u64);
            let val_w = if val.width == mem.data_width {
                val.clone()
            } else {
                val.resize_zext(mem.data_width)
            };
            let _ = writeln!(
                out,
                "(assert (=> {guard_smt} (= (select {init_target} {}) {})))",
                smt_const(&addr_bits),
                smt_const(&val_w)
            );
        }
    }
    out
}

pub fn encode_assumes(m: &Module, step: usize) -> String {
    let mut cache = StepCache {
        step,
        tag: format!("a{}", next_query_tag()),
        names: HashMap::new(),
    };
    encode_assumes_cached(m, step, &mut cache)
}

pub fn encode_assumes_cached(m: &Module, step: usize, cache: &mut StepCache) -> String {
    let mut out = String::new();
    for p in &m.properties {
        if p.kind == PropertyKind::Assume {
            let en = emit_expr_dag(m, p.en, step, &cache.tag, &mut cache.names, &mut out);
            let cond = emit_expr_dag(m, p.cond, step, &cache.tag, &mut cache.names, &mut out);
            let _ = writeln!(out, "(assert (=> (= {en} #b1) (= {cond} #b1)))");
        }
    }
    out
}

pub fn encode_asserts_hold(m: &Module, step: usize) -> String {
    let mut cache = StepCache {
        step,
        tag: format!("h{}", next_query_tag()),
        names: HashMap::new(),
    };
    encode_asserts_hold_cached(m, step, &mut cache)
}

pub fn encode_asserts_hold_cached(m: &Module, step: usize, cache: &mut StepCache) -> String {
    let mut out = String::new();
    for p in &m.properties {
        if p.kind == PropertyKind::Assert {
            let en = emit_expr_dag(m, p.en, step, &cache.tag, &mut cache.names, &mut out);
            let cond = emit_expr_dag(m, p.cond, step, &cache.tag, &mut cache.names, &mut out);
            let _ = writeln!(out, "(assert (=> (= {en} #b1) (= {cond} #b1)))");
        }
    }
    out
}

/// Emit a single assertion-failure formula `(and (= en #b1) (= cond #b0))` with DAG-shared `defs`.
pub fn encode_assert_failure(m: &Module, prop_idx: usize, step: usize) -> (String, String) {
    let mut cache = StepCache {
        step,
        tag: format!("f{}", next_query_tag()),
        names: HashMap::new(),
    };
    encode_assert_failure_cached(m, prop_idx, step, &mut cache)
}

pub fn encode_assert_failure_cached(
    m: &Module,
    prop_idx: usize,
    step: usize,
    cache: &mut StepCache,
) -> (String, String) {
    let mut defs = String::new();
    let p = &m.properties[prop_idx];
    let en = emit_expr_dag(m, p.en, step, &cache.tag, &mut cache.names, &mut defs);
    let cond = emit_expr_dag(m, p.cond, step, &cache.tag, &mut cache.names, &mut defs);
    let formula = format!("(and (= {en} #b1) (= {cond} #b0))");
    (defs, formula)
}

/// Emit a single cover-hit formula `(and (= en #b1) (= cond #b1))` with DAG-shared `defs`.
pub fn encode_cover_hit(m: &Module, prop_idx: usize, step: usize) -> (String, String) {
    let mut cache = StepCache {
        step,
        tag: format!("v{}", next_query_tag()),
        names: HashMap::new(),
    };
    encode_cover_hit_cached(m, prop_idx, step, &mut cache)
}

pub fn encode_cover_hit_cached(
    m: &Module,
    prop_idx: usize,
    step: usize,
    cache: &mut StepCache,
) -> (String, String) {
    let mut defs = String::new();
    let p = &m.properties[prop_idx];
    let en = emit_expr_dag(m, p.en, step, &cache.tag, &mut cache.names, &mut defs);
    let cond = emit_expr_dag(m, p.cond, step, &cache.tag, &mut cache.names, &mut defs);
    let formula = format!("(and (= {en} #b1) (= {cond} #b1))");
    (defs, formula)
}

/// Dump a readable 2-step standalone SMT-LIB2 file representing the transition system.
pub fn dump_standalone_smt2(m: &Module) -> String {
    let mut out = header(m);
    let _ = writeln!(out, "; Module: {}", m.name);
    let _ = writeln!(out, "; Step 0 (initial state)");
    out.push_str(&encode_step(m, 0, true, None));
    out.push_str(&encode_assumes(m, 0));
    let _ = writeln!(out, "; Step 1 (transition)");
    out.push_str(&encode_step(m, 1, false, Some(0)));
    out.push_str(&encode_assumes(m, 1));
    out
}

fn emit_expr_dag(
    m: &Module,
    id: ExprId,
    step: usize,
    tag: &str,
    cache: &mut HashMap<ExprId, String>,
    defs: &mut String,
) -> String {
    if let Some(s) = cache.get(&id) {
        return s.clone();
    }
    match &m.expr(id).kind {
        ExprKind::Const(c) => return smt_const(c),
        ExprKind::Signal(s) => return sig_name(*s, step),
        _ => {}
    }
    let body = match &m.expr(id).kind {
        ExprKind::Const(_) | ExprKind::Signal(_) => unreachable!(),
        ExprKind::Not(a) => {
            let a = emit_expr_dag(m, *a, step, tag, cache, defs);
            format!("(bvnot {a})")
        }
        ExprKind::Neg(a) => {
            let a = emit_expr_dag(m, *a, step, tag, cache, defs);
            format!("(bvneg {a})")
        }
        ExprKind::RedAnd(a) => {
            let w = m.width(*a);
            let a = emit_expr_dag(m, *a, step, tag, cache, defs);
            let ones = "1".repeat(w as usize);
            format!("(ite (= {a} #b{ones}) #b1 #b0)")
        }
        ExprKind::RedOr(a) => {
            let w = m.width(*a);
            let a = emit_expr_dag(m, *a, step, tag, cache, defs);
            let zeros = "0".repeat(w as usize);
            format!("(ite (= {a} #b{zeros}) #b0 #b1)")
        }
        ExprKind::RedXor(a) => {
            let w = m.width(*a);
            let a = emit_expr_dag(m, *a, step, tag, cache, defs);
            if w == 1 {
                a
            } else {
                // Balanced binary XOR tree (O(log w) depth instead of O(w)).
                let mut level: Vec<String> = (0..w)
                    .map(|i| format!("((_ extract {i} {i}) {a})"))
                    .collect();
                while level.len() > 1 {
                    let mut next = Vec::with_capacity(level.len().div_ceil(2));
                    let mut it = level.into_iter();
                    while let Some(lhs) = it.next() {
                        if let Some(rhs) = it.next() {
                            next.push(format!("(bvxor {lhs} {rhs})"));
                        } else {
                            next.push(lhs);
                        }
                    }
                    level = next;
                }
                level.pop().unwrap()
            }
        }
        ExprKind::Add(a, b) => bin("bvadd", m, *a, *b, step, tag, cache, defs),
        ExprKind::Sub(a, b) => bin("bvsub", m, *a, *b, step, tag, cache, defs),
        ExprKind::Mul(a, b) => bin("bvmul", m, *a, *b, step, tag, cache, defs),
        ExprKind::UDiv(a, b) => bin("bvudiv", m, *a, *b, step, tag, cache, defs),
        ExprKind::SDiv(a, b) => bin("bvsdiv", m, *a, *b, step, tag, cache, defs),
        ExprKind::UMod(a, b) => bin("bvurem", m, *a, *b, step, tag, cache, defs),
        ExprKind::SMod(a, b) => bin("bvsrem", m, *a, *b, step, tag, cache, defs),
        ExprKind::And(a, b) => bin("bvand", m, *a, *b, step, tag, cache, defs),
        ExprKind::Or(a, b) => bin("bvor", m, *a, *b, step, tag, cache, defs),
        ExprKind::Xor(a, b) => bin("bvxor", m, *a, *b, step, tag, cache, defs),
        ExprKind::Shl(a, b) => bin("bvshl", m, *a, *b, step, tag, cache, defs),
        ExprKind::Lshr(a, b) => bin("bvlshr", m, *a, *b, step, tag, cache, defs),
        ExprKind::Ashr(a, b) => bin("bvashr", m, *a, *b, step, tag, cache, defs),
        ExprKind::Eq(a, b) => cmp("=", m, *a, *b, step, tag, cache, defs),
        ExprKind::Ne(a, b) => {
            let a = emit_expr_dag(m, *a, step, tag, cache, defs);
            let b = emit_expr_dag(m, *b, step, tag, cache, defs);
            format!("(ite (= {a} {b}) #b0 #b1)")
        }
        ExprKind::Ult(a, b) => cmp("bvult", m, *a, *b, step, tag, cache, defs),
        ExprKind::Ule(a, b) => cmp("bvule", m, *a, *b, step, tag, cache, defs),
        ExprKind::Slt(a, b) => cmp("bvslt", m, *a, *b, step, tag, cache, defs),
        ExprKind::Sle(a, b) => cmp("bvsle", m, *a, *b, step, tag, cache, defs),
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            let c = emit_expr_dag(m, *cond, step, tag, cache, defs);
            let t = emit_expr_dag(m, *then_val, step, tag, cache, defs);
            let e = emit_expr_dag(m, *else_val, step, tag, cache, defs);
            format!("(ite (= {c} #b1) {t} {e})")
        }
        ExprKind::Concat(parts) => {
            let mut acc = emit_expr_dag(m, parts[0], step, tag, cache, defs);
            for &p in &parts[1..] {
                let ps = emit_expr_dag(m, p, step, tag, cache, defs);
                acc = format!("(concat {acc} {ps})");
            }
            acc
        }
        ExprKind::Slice { expr, hi, lo } => {
            let e = emit_expr_dag(m, *expr, step, tag, cache, defs);
            format!("((_ extract {hi} {lo}) {e})")
        }
        ExprKind::Zext { expr, width } => {
            let ew = m.width(*expr);
            let e = emit_expr_dag(m, *expr, step, tag, cache, defs);
            if *width > ew {
                format!("((_ zero_extend {}) {e})", *width - ew)
            } else if *width == ew {
                e
            } else {
                format!("((_ extract {} 0) {e})", width.saturating_sub(1))
            }
        }
        ExprKind::Sext { expr, width } => {
            let ew = m.width(*expr);
            let e = emit_expr_dag(m, *expr, step, tag, cache, defs);
            if *width > ew {
                format!("((_ sign_extend {}) {e})", *width - ew)
            } else if *width == ew {
                e
            } else {
                format!("((_ extract {} 0) {e})", width.saturating_sub(1))
            }
        }
        ExprKind::MemRead { mem, addr } => {
            let a = emit_expr_dag(m, *addr, step, tag, cache, defs);
            format!("(select {} {a})", mem_name(*mem, step))
        }
    };
    let w = m.width(id);
    let sym = format!("e_{tag}_{}", id.0);
    let _ = writeln!(defs, "(declare-fun {sym} () (_ BitVec {w}))");
    let _ = writeln!(defs, "(assert (= {sym} {body}))");
    cache.insert(id, sym.clone());
    sym
}

#[allow(clippy::too_many_arguments)]
fn bin(
    op: &str,
    m: &Module,
    a: ExprId,
    b: ExprId,
    step: usize,
    tag: &str,
    cache: &mut HashMap<ExprId, String>,
    defs: &mut String,
) -> String {
    let a = emit_expr_dag(m, a, step, tag, cache, defs);
    let b = emit_expr_dag(m, b, step, tag, cache, defs);
    format!("({op} {a} {b})")
}

#[allow(clippy::too_many_arguments)]
fn cmp(
    op: &str,
    m: &Module,
    a: ExprId,
    b: ExprId,
    step: usize,
    tag: &str,
    cache: &mut HashMap<ExprId, String>,
    defs: &mut String,
) -> String {
    let a = emit_expr_dag(m, a, step, tag, cache, defs);
    let b = emit_expr_dag(m, b, step, tag, cache, defs);
    format!("(ite ({op} {a} {b}) #b1 #b0)")
}
