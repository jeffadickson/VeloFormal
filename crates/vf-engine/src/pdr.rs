use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use vf_ir::{ConstBits, ExprId, ExprKind, Ff, MemId, Module, Property, PropertyKind, SignalId, SignalKind};
use vf_smt::aiger::bitblast_to_aig;
use vf_smt::solver::{resolve_solver_bin, CancelToken};

use crate::bmc::{run_bmc, BmcConfig, BmcOutcome};
use crate::kind::ProveOutcome;

static AIG_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdrStrategy {
    /// Combinational + sequential AIG simplification (`strash; dc2; scorr -C 500; dc2`) followed by IC3/PDR.
    PdrSimplified,
    /// Raw ABC `pdr` with no pre-simplification.
    PdrRaw,
    /// Combinational AIG simplification (`strash; dc2`) followed by Craig interpolation (`int -k`).
    Interpolation,
}

impl Default for PdrStrategy {
    fn default() -> Self {
        Self::PdrSimplified
    }
}

#[derive(Debug, Clone)]
pub struct PdrConfig {
    /// ABC binary (`yosys-abc` or `abc`).
    pub abc_bin: String,
    /// SMT solver used only to reconstruct a word-level VCD counterexample if ABC finds a bug.
    pub smt_solver: String,
    /// Bit-level verification strategy (AIG pre-simplification + PDR or Craig interpolation).
    pub strategy: PdrStrategy,
}

impl Default for PdrConfig {
    fn default() -> Self {
        Self {
            abc_bin: default_abc_bin(),
            smt_solver: "z3".to_string(),
            strategy: PdrStrategy::PdrSimplified,
        }
    }
}

fn default_abc_bin() -> String {
    for cand in ["yosys-abc", "abc"] {
        if Command::new(cand)
            .args(["-c", "version"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return cand.to_string();
        }
    }
    "yosys-abc".to_string()
}

/// Prove unbounded safety via ABC bit-level engines (`strash; dc2; scorr; dc2; pdr` or `int -k`)
/// on bit-blasted AIGER 1.0. Unlike k-induction, PDR & Craig interpolation automatically discover
/// inductive invariants for non-inductive properties.
pub fn run_pdr(m: &Module, cfg: &PdrConfig) -> Result<ProveOutcome> {
    run_pdr_cancellable(m, cfg, None)
}

/// Cancellable ABC bit-level engine runner used by the parallel portfolio.
pub fn run_pdr_cancellable(
    m: &Module,
    cfg: &PdrConfig,
    cancel: Option<Arc<CancelToken>>,
) -> Result<ProveOutcome> {
    // Sound over-approximation: scalarize packed FF/comb slices first so unrelated datapath lanes
    // (and memories) are pruned, drop unrelated assumptions, and accelerate arithmetic counters
    // with Z3 Spacer global CHC before falling back to bit-level ABC PDR.
    if !cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
        if let Some(abs_m) = build_assert_cone_abstraction(m) {
            if cfg.strategy == PdrStrategy::PdrSimplified {
                if let Some(ProveOutcome::Proved { k }) =
                    try_spacer_horn_prove(&abs_m, cancel.clone())
                {
                    return Ok(ProveOutcome::Proved { k });
                }
            }
            // Over-approximated abstraction: skip BMC trace reconstruction on spurious CEXs!
            if let Ok(ProveOutcome::Proved { k }) =
                run_pdr_single_inner(&abs_m, cfg, cancel.clone(), false)
            {
                return Ok(ProveOutcome::Proved { k });
            }
        } else if cfg.strategy == PdrStrategy::PdrSimplified {
            if let Some(ProveOutcome::Proved { k }) = try_spacer_horn_prove(m, cancel.clone()) {
                return Ok(ProveOutcome::Proved { k });
            }
        }
    }

    let res = run_pdr_single(m, cfg, cancel.clone());
    if cfg.strategy == PdrStrategy::PdrSimplified
        && !cancel.as_ref().is_some_and(|c| c.is_cancelled())
        && matches!(res, Err(_) | Ok(ProveOutcome::Unknown { .. }))
    {
        let mut raw_cfg = cfg.clone();
        raw_cfg.strategy = PdrStrategy::PdrRaw;
        return run_pdr_single(m, &raw_cfg, cancel);
    }
    res
}

fn collect_cone(
    m: &Module,
    seeds: &[ExprId],
    comb_map: &HashMap<SignalId, ExprId>,
    ff_map: &HashMap<SignalId, &Ff>,
    follow_seq: bool,
) -> (HashSet<SignalId>, HashSet<MemId>) {
    let mut sigs = HashSet::new();
    let mut mems = HashSet::new();
    let mut work: Vec<ExprId> = seeds.to_vec();
    let mut visited = HashSet::new();
    while let Some(e) = work.pop() {
        if !visited.insert(e) {
            continue;
        }
        match &m.expr(e).kind {
            ExprKind::Const(_) => {}
            ExprKind::Signal(s) => {
                if sigs.insert(*s) {
                    if let Some(&val) = comb_map.get(s) {
                        work.push(val);
                    }
                    if follow_seq {
                        if let Some(ff) = ff_map.get(s) {
                            work.push(ff.next);
                            if let Some(ar) = &ff.async_reset {
                                work.push(ar.cond);
                                work.push(ar.reset_val);
                            }
                        }
                    }
                }
            }
            ExprKind::MemRead { mem, addr } => {
                work.push(*addr);
                if mems.insert(*mem) && follow_seq {
                    for mw in m
                        .mem_writes
                        .iter()
                        .chain(m.comb_mem_writes.iter())
                        .filter(|w| w.mem == *mem)
                    {
                        work.push(mw.addr);
                        work.push(mw.data);
                        work.push(mw.enable);
                    }
                }
            }
            ExprKind::Not(a)
            | ExprKind::Neg(a)
            | ExprKind::RedAnd(a)
            | ExprKind::RedOr(a)
            | ExprKind::RedXor(a)
            | ExprKind::Slice { expr: a, .. }
            | ExprKind::Zext { expr: a, .. }
            | ExprKind::Sext { expr: a, .. } => work.push(*a),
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
                work.push(*a);
                work.push(*b);
            }
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => {
                work.push(*cond);
                work.push(*then_val);
                work.push(*else_val);
            }
            ExprKind::Concat(parts) => work.extend(parts.iter().copied()),
        }
    }
    (sigs, mems)
}

fn split_top_and(m: &Module, e: ExprId, out: &mut Vec<ExprId>) {
    if let ExprKind::And(a, b) = m.expr(e).kind {
        split_top_and(m, a, out);
        split_top_and(m, b, out);
    } else {
        out.push(e);
    }
}

fn build_assert_cone_abstraction(m: &Module) -> Option<Module> {
    let mut work_m = m.clone();
    let scalarized = scalarize_packed_slices(&mut work_m);

    let comb_map: HashMap<SignalId, ExprId> =
        work_m.comb.iter().map(|c| (c.signal, c.value)).collect();
    let ff_map: HashMap<SignalId, &Ff> = work_m.ffs.iter().map(|f| (f.signal, f)).collect();

    let mut assert_seeds = Vec::new();
    for p in &work_m.properties {
        if p.kind == PropertyKind::Assert {
            assert_seeds.push(p.en);
            assert_seeds.push(p.cond);
        }
    }
    if assert_seeds.is_empty() {
        return None;
    }

    let (assert_sigs, assert_mems) =
        collect_cone(&work_m, &assert_seeds, &comb_map, &ff_map, true);
    let init_sig = work_m.find_signal("$initstate");

    let in_assert_cone = |sigs: &HashSet<SignalId>, mems: &HashSet<MemId>| -> bool {
        sigs.iter()
            .all(|s| Some(*s) == init_sig || assert_sigs.contains(s))
            && mems.iter().all(|mem| assert_mems.contains(mem))
    };

    let mut kept_props: Vec<Property> = Vec::new();
    let mut dropped = false;
    let mut conjoin_todo: Vec<(Property, Vec<ExprId>)> = Vec::new();

    for p in &work_m.properties {
        match p.kind {
            PropertyKind::Assert => kept_props.push(p.clone()),
            PropertyKind::Assume => {
                let is_init_assume = init_sig.is_some()
                    && matches!(work_m.expr(p.en).kind, ExprKind::Signal(s) if Some(s) == init_sig);
                if is_init_assume {
                    let mut conjuncts = Vec::new();
                    split_top_and(&work_m, p.cond, &mut conjuncts);
                    let mut kept_conj = Vec::new();
                    for c in &conjuncts {
                        let (sigs, mems) =
                            collect_cone(&work_m, &[*c], &comb_map, &ff_map, false);
                        if in_assert_cone(&sigs, &mems) {
                            kept_conj.push(*c);
                        }
                    }
                    if kept_conj.len() == conjuncts.len() {
                        kept_props.push(p.clone());
                    } else if !kept_conj.is_empty() {
                        dropped = true;
                        conjoin_todo.push((p.clone(), kept_conj));
                    } else {
                        dropped = true;
                    }
                } else {
                    let (sigs, mems) =
                        collect_cone(&work_m, &[p.en, p.cond], &comb_map, &ff_map, true);
                    if in_assert_cone(&sigs, &mems) {
                        kept_props.push(p.clone());
                    } else {
                        dropped = true;
                    }
                }
            }
            PropertyKind::Cover | PropertyKind::Live | PropertyKind::Fair => {
                dropped = true;
            }
        }
    }

    if !dropped && !scalarized {
        return None;
    }

    if dropped {
        for (mut p, conj) in conjoin_todo {
            let mut acc = conj[0];
            for &c in &conj[1..] {
                acc = work_m.intern(1, ExprKind::And(acc, c));
            }
            p.cond = acc;
            kept_props.push(p);
        }
        work_m.properties = kept_props;
    }
    vf_ir::passes::coi_prune(&mut work_m);
    let _ = work_m.topo_sort_comb();
    Some(work_m)
}

fn const_slice(c: &ConstBits, hi: u32, lo: u32) -> ConstBits {
    let start = (c.width - 1 - hi) as usize;
    let end = (c.width - lo) as usize;
    ConstBits::new(hi - lo + 1, &c.bits[start..end])
}

fn expr_mentions_sig(m: &Module, root: ExprId, target: SignalId) -> bool {
    let mut stack = vec![root];
    let mut seen = HashSet::new();
    while let Some(e) = stack.pop() {
        if !seen.insert(e) {
            continue;
        }
        match &m.expr(e).kind {
            ExprKind::Const(_) => {}
            ExprKind::Signal(s) => {
                if *s == target {
                    return true;
                }
            }
            ExprKind::Not(a)
            | ExprKind::Neg(a)
            | ExprKind::RedAnd(a)
            | ExprKind::RedOr(a)
            | ExprKind::RedXor(a)
            | ExprKind::Slice { expr: a, .. }
            | ExprKind::Zext { expr: a, .. }
            | ExprKind::Sext { expr: a, .. }
            | ExprKind::MemRead { addr: a, .. } => stack.push(*a),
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
                stack.push(*a);
                stack.push(*b);
            }
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => {
                stack.push(*cond);
                stack.push(*then_val);
                stack.push(*else_val);
            }
            ExprKind::Concat(parts) => stack.extend(parts.iter().copied()),
        }
    }
    false
}

/// Push slice `[hi:lo]` through structural / lane-preserving operations (`Mux`, `Concat`, `Slice`,
/// `Const`, `Zext`, bitwise `Not`/`And`/`Or`/`Xor`). For FF scalarization, `target_ff = Some((orig,
/// slice_sig, target_hi, target_lo))` ensures self-references to `orig` stay exact within `[target_hi:target_lo]`.
fn project_expr_slice(
    m: &mut Module,
    expr: ExprId,
    hi: u32,
    lo: u32,
    target_ff: Option<(SignalId, SignalId, u32, u32)>,
    depth: usize,
) -> Option<ExprId> {
    let w = m.width(expr);
    if lo > hi || hi >= w || depth > 32 {
        return None;
    }
    if lo == 0 && hi == w - 1 {
        if let Some((orig, slice_sig, t_hi, t_lo)) = target_ff {
            if let ExprKind::Signal(s) = m.expr(expr).kind {
                if s == orig {
                    return if hi == t_hi && lo == t_lo {
                        Some(m.sig_expr(slice_sig))
                    } else {
                        None
                    };
                }
            }
            if expr_mentions_sig(m, expr, orig) {
                // Fall through to decompose structurally so `orig` isn't left un-sliced.
            } else {
                return Some(expr);
            }
        } else {
            return Some(expr);
        }
    }

    let kind = m.expr(expr).kind.clone();
    match kind {
        ExprKind::Const(c) => Some(m.c_bits(const_slice(&c, hi, lo))),
        ExprKind::Signal(s) => {
            if let Some((orig, slice_sig, t_hi, t_lo)) = target_ff {
                if s == orig {
                    return if hi == t_hi && lo == t_lo {
                        Some(m.sig_expr(slice_sig))
                    } else {
                        None
                    };
                }
            }
            Some(m.slice(expr, hi, lo))
        }
        ExprKind::Slice {
            expr: inner,
            lo: inner_lo,
            ..
        } => project_expr_slice(m, inner, hi + inner_lo, lo + inner_lo, target_ff, depth + 1),
        ExprKind::Concat(parts) => {
            let mut cur_hi = w;
            let mut out = Vec::new();
            for p in parts {
                let pw = m.width(p);
                let cur_lo = cur_hi - pw;
                let part_hi = cur_hi - 1;
                if part_hi >= lo && cur_lo <= hi {
                    let o_hi = part_hi.min(hi) - cur_lo;
                    let o_lo = cur_lo.max(lo) - cur_lo;
                    out.push(project_expr_slice(
                        m,
                        p,
                        o_hi,
                        o_lo,
                        target_ff,
                        depth + 1,
                    )?);
                }
                cur_hi = cur_lo;
            }
            Some(m.concat(out))
        }
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            let t = project_expr_slice(m, then_val, hi, lo, target_ff, depth + 1)?;
            let e = project_expr_slice(m, else_val, hi, lo, target_ff, depth + 1)?;
            Some(m.mux(cond, t, e))
        }
        ExprKind::Not(a) => {
            let a_s = project_expr_slice(m, a, hi, lo, target_ff, depth + 1)?;
            Some(m.not(a_s))
        }
        ExprKind::And(a, b) => {
            let a_s = project_expr_slice(m, a, hi, lo, target_ff, depth + 1)?;
            let b_s = project_expr_slice(m, b, hi, lo, target_ff, depth + 1)?;
            Some(m.intern(hi - lo + 1, ExprKind::And(a_s, b_s)))
        }
        ExprKind::Or(a, b) => {
            let a_s = project_expr_slice(m, a, hi, lo, target_ff, depth + 1)?;
            let b_s = project_expr_slice(m, b, hi, lo, target_ff, depth + 1)?;
            Some(m.intern(hi - lo + 1, ExprKind::Or(a_s, b_s)))
        }
        ExprKind::Xor(a, b) => {
            let a_s = project_expr_slice(m, a, hi, lo, target_ff, depth + 1)?;
            let b_s = project_expr_slice(m, b, hi, lo, target_ff, depth + 1)?;
            Some(m.intern(hi - lo + 1, ExprKind::Xor(a_s, b_s)))
        }
        ExprKind::Zext { expr: inner, .. } => {
            let iw = m.width(inner);
            if hi < iw {
                project_expr_slice(m, inner, hi, lo, target_ff, depth + 1)
            } else if lo >= iw {
                Some(m.c_u64(hi - lo + 1, 0))
            } else {
                let sub = project_expr_slice(m, inner, iw - 1, lo, target_ff, depth + 1)?;
                Some(m.intern(
                    hi - lo + 1,
                    ExprKind::Zext {
                        expr: sub,
                        width: hi - lo + 1,
                    },
                ))
            }
        }
        _ => {
            if let Some((orig, ..)) = target_ff {
                if expr_mentions_sig(m, expr, orig) {
                    return None;
                }
            }
            Some(m.slice(expr, hi, lo))
        }
    }
}

fn rewrite_expr_dag(
    m: &mut Module,
    e: ExprId,
    rewrites: &HashMap<ExprId, ExprId>,
    memo: &mut HashMap<ExprId, ExprId>,
) -> ExprId {
    if let Some(&cached) = memo.get(&e) {
        return cached;
    }
    if let Some(&repl) = rewrites.get(&e) {
        memo.insert(e, repl);
        return repl;
    }
    let w = m.width(e);
    let kind = m.expr(e).kind.clone();
    let res = match kind {
        ExprKind::Const(_) | ExprKind::Signal(_) => e,
        ExprKind::Not(a) => {
            let na = rewrite_expr_dag(m, a, rewrites, memo);
            if na == a {
                e
            } else {
                m.intern(w, ExprKind::Not(na))
            }
        }
        ExprKind::Neg(a) => {
            let na = rewrite_expr_dag(m, a, rewrites, memo);
            if na == a {
                e
            } else {
                m.intern(w, ExprKind::Neg(na))
            }
        }
        ExprKind::RedAnd(a) => {
            let na = rewrite_expr_dag(m, a, rewrites, memo);
            if na == a {
                e
            } else {
                m.intern(w, ExprKind::RedAnd(na))
            }
        }
        ExprKind::RedOr(a) => {
            let na = rewrite_expr_dag(m, a, rewrites, memo);
            if na == a {
                e
            } else {
                m.intern(w, ExprKind::RedOr(na))
            }
        }
        ExprKind::RedXor(a) => {
            let na = rewrite_expr_dag(m, a, rewrites, memo);
            if na == a {
                e
            } else {
                m.intern(w, ExprKind::RedXor(na))
            }
        }
        ExprKind::Slice { expr, hi, lo } => {
            let ne = rewrite_expr_dag(m, expr, rewrites, memo);
            if ne == expr {
                e
            } else {
                m.slice(ne, hi, lo)
            }
        }
        ExprKind::Zext { expr, width } => {
            let ne = rewrite_expr_dag(m, expr, rewrites, memo);
            if ne == expr {
                e
            } else {
                m.intern(width, ExprKind::Zext { expr: ne, width })
            }
        }
        ExprKind::Sext { expr, width } => {
            let ne = rewrite_expr_dag(m, expr, rewrites, memo);
            if ne == expr {
                e
            } else {
                m.intern(width, ExprKind::Sext { expr: ne, width })
            }
        }
        ExprKind::MemRead { mem, addr } => {
            let na = rewrite_expr_dag(m, addr, rewrites, memo);
            if na == addr {
                e
            } else {
                m.intern(w, ExprKind::MemRead { mem, addr: na })
            }
        }
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            let nc = rewrite_expr_dag(m, cond, rewrites, memo);
            let nt = rewrite_expr_dag(m, then_val, rewrites, memo);
            let ne = rewrite_expr_dag(m, else_val, rewrites, memo);
            if nc == cond && nt == then_val && ne == else_val {
                e
            } else {
                m.mux(nc, nt, ne)
            }
        }
        ExprKind::Concat(parts) => {
            let nparts: Vec<ExprId> = parts
                .iter()
                .map(|&p| rewrite_expr_dag(m, p, rewrites, memo))
                .collect();
            if nparts == parts {
                e
            } else {
                m.concat(nparts)
            }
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
            let na = rewrite_expr_dag(m, a, rewrites, memo);
            let nb = rewrite_expr_dag(m, b, rewrites, memo);
            if na == a && nb == b {
                e
            } else {
                let new_kind = match kind {
                    ExprKind::Add(_, _) => ExprKind::Add(na, nb),
                    ExprKind::Sub(_, _) => ExprKind::Sub(na, nb),
                    ExprKind::Mul(_, _) => ExprKind::Mul(na, nb),
                    ExprKind::UDiv(_, _) => ExprKind::UDiv(na, nb),
                    ExprKind::SDiv(_, _) => ExprKind::SDiv(na, nb),
                    ExprKind::UMod(_, _) => ExprKind::UMod(na, nb),
                    ExprKind::SMod(_, _) => ExprKind::SMod(na, nb),
                    ExprKind::And(_, _) => ExprKind::And(na, nb),
                    ExprKind::Or(_, _) => ExprKind::Or(na, nb),
                    ExprKind::Xor(_, _) => ExprKind::Xor(na, nb),
                    ExprKind::Shl(_, _) => ExprKind::Shl(na, nb),
                    ExprKind::Lshr(_, _) => ExprKind::Lshr(na, nb),
                    ExprKind::Ashr(_, _) => ExprKind::Ashr(na, nb),
                    ExprKind::Eq(_, _) => ExprKind::Eq(na, nb),
                    ExprKind::Ne(_, _) => ExprKind::Ne(na, nb),
                    ExprKind::Ult(_, _) => ExprKind::Ult(na, nb),
                    ExprKind::Ule(_, _) => ExprKind::Ule(na, nb),
                    ExprKind::Slt(_, _) => ExprKind::Slt(na, nb),
                    ExprKind::Sle(_, _) => ExprKind::Sle(na, nb),
                    _ => unreachable!(),
                };
                m.intern(w, new_kind)
            }
        }
    };
    memo.insert(e, res);
    res
}

fn scalarize_packed_slices(m: &mut Module) -> bool {
    let mut ff_slice_cache: HashMap<(SignalId, u32, u32), SignalId> = HashMap::new();
    let mut any_changed = false;

    for _pass in 0..8 {
        let mut ff_counts: HashMap<SignalId, usize> = HashMap::new();
        let mut ff_idx_map: HashMap<SignalId, usize> = HashMap::new();
        for (i, ff) in m.ffs.iter().enumerate() {
            *ff_counts.entry(ff.signal).or_default() += 1;
            ff_idx_map.insert(ff.signal, i);
        }
        let mut comb_counts: HashMap<SignalId, usize> = HashMap::new();
        let mut comb_map: HashMap<SignalId, ExprId> = HashMap::new();
        for ca in &m.comb {
            *comb_counts.entry(ca.signal).or_default() += 1;
            if !ff_counts.contains_key(&ca.signal) {
                comb_map.insert(ca.signal, ca.value);
            }
        }

        let mut work: Vec<ExprId> = Vec::new();
        for p in &m.properties {
            if matches!(p.kind, PropertyKind::Assert | PropertyKind::Assume) {
                work.push(p.en);
                work.push(p.cond);
            }
        }
        let mut visited_exprs = HashSet::new();
        let mut visited_sigs = HashSet::new();
        let mut slice_candidates = Vec::new();
        while let Some(e) = work.pop() {
            if !visited_exprs.insert(e) {
                continue;
            }
            match &m.expr(e).kind {
                ExprKind::Const(_) => {}
                ExprKind::Signal(s) => {
                    if visited_sigs.insert(*s) {
                        if let Some(&rhs) = comb_map.get(s) {
                            work.push(rhs);
                        }
                        if let Some(&fi) = ff_idx_map.get(s) {
                            work.push(m.ffs[fi].next);
                            if let Some(ar) = &m.ffs[fi].async_reset {
                                work.push(ar.cond);
                                work.push(ar.reset_val);
                            }
                        }
                    }
                }
                ExprKind::Slice { expr, hi, lo } => {
                    slice_candidates.push((e, *expr, *hi, *lo));
                    work.push(*expr);
                }
                ExprKind::Not(a)
                | ExprKind::Neg(a)
                | ExprKind::RedAnd(a)
                | ExprKind::RedOr(a)
                | ExprKind::RedXor(a)
                | ExprKind::Zext { expr: a, .. }
                | ExprKind::Sext { expr: a, .. }
                | ExprKind::MemRead { addr: a, .. } => work.push(*a),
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
                    work.push(*a);
                    work.push(*b);
                }
                ExprKind::Mux {
                    cond,
                    then_val,
                    else_val,
                } => {
                    work.push(*cond);
                    work.push(*then_val);
                    work.push(*else_val);
                }
                ExprKind::Concat(parts) => work.extend(parts.iter().copied()),
            }
        }

        let mut rewrites: HashMap<ExprId, ExprId> = HashMap::new();
        for (slice_e, inner, hi, lo) in slice_candidates {
            let iw = m.width(inner);
            if lo > hi || hi >= iw || (lo == 0 && hi == iw - 1) {
                continue;
            }
            let ExprKind::Signal(sig) = m.expr(inner).kind else {
                continue;
            };
            if comb_counts.get(&sig) == Some(&1) {
                if let Some(&rhs) = comb_map.get(&sig) {
                    let pushable = matches!(
                        m.expr(rhs).kind,
                        ExprKind::Const(_)
                            | ExprKind::Signal(_)
                            | ExprKind::Slice { .. }
                            | ExprKind::Concat(_)
                            | ExprKind::Mux { .. }
                            | ExprKind::Not(_)
                            | ExprKind::And(_, _)
                            | ExprKind::Or(_, _)
                            | ExprKind::Xor(_, _)
                            | ExprKind::Zext { .. }
                    );
                    if pushable {
                        if let Some(proj) = project_expr_slice(m, rhs, hi, lo, None, 0) {
                            if proj != slice_e {
                                rewrites.insert(slice_e, proj);
                            }
                        }
                    }
                }
            } else if ff_counts.get(&sig) == Some(&1) {
                if let Some(&sl_sig) = ff_slice_cache.get(&(sig, hi, lo)) {
                    let repl = m.sig_expr(sl_sig);
                    rewrites.insert(slice_e, repl);
                    continue;
                }
                if ff_slice_cache.len() >= 128 {
                    continue;
                }
                let fi = ff_idx_map[&sig];
                let sl_name = format!("__vf_sl_{}_{}_{}", sig.0, hi, lo);
                if m.find_signal(&sl_name).is_some() {
                    continue;
                }
                let sl_w = hi - lo + 1;
                let sl_sig = m.add_signal(sl_name, sl_w, false, SignalKind::Reg);
                let orig_next = m.ffs[fi].next;
                let orig_ar = m.ffs[fi].async_reset.clone();
                let proj_next = project_expr_slice(
                    m,
                    orig_next,
                    hi,
                    lo,
                    Some((sig, sl_sig, hi, lo)),
                    0,
                );
                let proj_ar = match &orig_ar {
                    Some(ar) => project_expr_slice(
                        m,
                        ar.reset_val,
                        hi,
                        lo,
                        Some((sig, sl_sig, hi, lo)),
                        0,
                    )
                    .map(|rv| vf_ir::AsyncReset {
                        cond: ar.cond,
                        reset_val: rv,
                    }),
                    None => None,
                };
                if let Some(pnext) = proj_next {
                    if orig_ar.is_some() && proj_ar.is_none() {
                        // Roll back the speculative signal if async reset projection failed.
                        if m.signals.last().map(|s| s.id) == Some(sl_sig) {
                            m.signals.pop();
                        }
                        continue;
                    }
                    let new_init = m.ffs[fi].init.as_ref().map(|c| const_slice(c, hi, lo));
                    m.signal_mut(sl_sig).init = new_init.clone();
                    let new_ff = Ff {
                        signal: sl_sig,
                        next: pnext,
                        init: new_init,
                        clock: m.ffs[fi].clock.clone(),
                        async_reset: proj_ar,
                    };
                    m.ffs.push(new_ff);
                    ff_slice_cache.insert((sig, hi, lo), sl_sig);
                    let repl = m.sig_expr(sl_sig);
                    rewrites.insert(slice_e, repl);
                } else if m.signals.last().map(|s| s.id) == Some(sl_sig) {
                    // Roll back speculative signal when next projection fails.
                    m.signals.pop();
                }
            }
        }

        if rewrites.is_empty() {
            break;
        }
        any_changed = true;
        let mut memo = HashMap::new();
        let comb_len = m.comb.len();
        for i in 0..comb_len {
            let v = m.comb[i].value;
            m.comb[i].value = rewrite_expr_dag(m, v, &rewrites, &mut memo);
        }
        let ffs_len = m.ffs.len();
        for i in 0..ffs_len {
            let nxt = m.ffs[i].next;
            m.ffs[i].next = rewrite_expr_dag(m, nxt, &rewrites, &mut memo);
            if let Some(mut ar) = m.ffs[i].async_reset.take() {
                ar.cond = rewrite_expr_dag(m, ar.cond, &rewrites, &mut memo);
                ar.reset_val = rewrite_expr_dag(m, ar.reset_val, &rewrites, &mut memo);
                m.ffs[i].async_reset = Some(ar);
            }
        }
        let mw_len = m.mem_writes.len();
        for i in 0..mw_len {
            let (a, d, e) = (
                m.mem_writes[i].addr,
                m.mem_writes[i].data,
                m.mem_writes[i].enable,
            );
            m.mem_writes[i].addr = rewrite_expr_dag(m, a, &rewrites, &mut memo);
            m.mem_writes[i].data = rewrite_expr_dag(m, d, &rewrites, &mut memo);
            m.mem_writes[i].enable = rewrite_expr_dag(m, e, &rewrites, &mut memo);
        }
        let cmw_len = m.comb_mem_writes.len();
        for i in 0..cmw_len {
            let (a, d, e) = (
                m.comb_mem_writes[i].addr,
                m.comb_mem_writes[i].data,
                m.comb_mem_writes[i].enable,
            );
            m.comb_mem_writes[i].addr = rewrite_expr_dag(m, a, &rewrites, &mut memo);
            m.comb_mem_writes[i].data = rewrite_expr_dag(m, d, &rewrites, &mut memo);
            m.comb_mem_writes[i].enable = rewrite_expr_dag(m, e, &rewrites, &mut memo);
        }
        let prop_len = m.properties.len();
        for i in 0..prop_len {
            let (en, cond) = (m.properties[i].en, m.properties[i].cond);
            m.properties[i].en = rewrite_expr_dag(m, en, &rewrites, &mut memo);
            m.properties[i].cond = rewrite_expr_dag(m, cond, &rewrites, &mut memo);
        }
    }
    any_changed
}

struct LiaChContext<'a> {
    m: &'a Module,
    comb_map: &'a HashMap<SignalId, ExprId>,
    sig_vars: HashMap<SignalId, String>,
    used_inputs: Vec<SignalId>,
    seen_inputs: HashSet<SignalId>,
    expr_cache: HashMap<ExprId, String>,
    comb_cache: HashMap<SignalId, String>,
    low_cache: HashMap<(ExprId, u32), String>,
    visiting_sigs: HashSet<SignalId>,
    lets: Vec<(String, String)>,
    tmp_seq: usize,
}

impl<'a> LiaChContext<'a> {
    fn fresh_let(&mut self, rhs: String) -> String {
        let name = format!("_l{}", self.tmp_seq);
        self.tmp_seq += 1;
        self.lets.push((name.clone(), rhs));
        name
    }

    fn as_int(&mut self, expr: ExprId) -> Option<String> {
        let s = self.emit(expr)?;
        if self.m.width(expr) == 1 {
            Some(format!("(ite {s} 1 0)"))
        } else {
            Some(s)
        }
    }

    fn pow2_str(w: u32) -> Option<String> {
        if w <= 64 {
            Some((1u128 << w).to_string())
        } else {
            None
        }
    }

    fn mask_str(w: u32) -> Option<String> {
        if w <= 64 {
            Some(((1u128 << w) - 1).to_string())
        } else {
            None
        }
    }

    /// Emit an SMT `Int` expression in `[0, 2^sw - 1]` equal to `expr[sw-1:0]`, pushing
    /// low-bit truncation structurally through `Zext`, `Sext`, `Add`, `Sub`, `Neg`, `Not`, `Mux`,
    /// and combinational wires so Z3 Spacer sees small modular bounds directly without `(mod _ 2^sw)`
    /// over 32-bit wrapped intermediates.
    fn emit_low_bits(&mut self, expr: ExprId, sw: u32) -> Option<String> {
        if sw == 0 || sw > 64 {
            return None;
        }
        if let Some(cached) = self.low_cache.get(&(expr, sw)) {
            return Some(cached.clone());
        }
        let ew = self.m.width(expr);
        if ew == 0 {
            return None;
        }
        if ew <= sw {
            let s = self.as_int(expr)?;
            self.low_cache.insert((expr, sw), s.clone());
            return Some(s);
        }

        let res = match &self.m.expr(expr).kind {
            ExprKind::Const(c) => const_slice(c, sw - 1, 0).to_u128()?.to_string(),
            ExprKind::Signal(s) => {
                let s = *s;
                if let Some(&rhs) = self.comb_map.get(&s) {
                    if !self.visiting_sigs.insert(s) {
                        return None;
                    }
                    let val = self.emit_low_bits(rhs, sw);
                    self.visiting_sigs.remove(&s);
                    val?
                } else {
                    let si = self.as_int(expr)?;
                    let modv = Self::pow2_str(sw)?;
                    self.fresh_let(format!("(mod {si} {modv})"))
                }
            }
            ExprKind::Zext { expr: inner, .. } => self.emit_low_bits(*inner, sw)?,
            ExprKind::Sext { expr: inner, .. } => {
                let iw = self.m.width(*inner);
                if iw >= sw {
                    self.emit_low_bits(*inner, sw)?
                } else if iw == 1 {
                    let si = self.emit(*inner)?;
                    let maxv = Self::mask_str(sw)?;
                    self.fresh_let(format!("(ite {si} {maxv} 0)"))
                } else {
                    let si = self.emit(*inner)?;
                    let msb = Self::pow2_str(iw - 1)?;
                    let diff = ((1u128 << sw) - (1u128 << iw)).to_string();
                    self.fresh_let(format!("(ite (>= {si} {msb}) (+ {si} {diff}) {si})"))
                }
            }
            ExprKind::Slice { expr: inner, lo: 0, .. } => self.emit_low_bits(*inner, sw)?,
            ExprKind::Add(a, b) => {
                let la = self.emit_low_bits(*a, sw)?;
                let lb = self.emit_low_bits(*b, sw)?;
                let modv = Self::pow2_str(sw)?;
                let sum = self.fresh_let(format!("(+ {la} {lb})"));
                self.fresh_let(format!("(ite (>= {sum} {modv}) (- {sum} {modv}) {sum})"))
            }
            ExprKind::Sub(a, b) => {
                let la = self.emit_low_bits(*a, sw)?;
                let lb = self.emit_low_bits(*b, sw)?;
                let modv = Self::pow2_str(sw)?;
                let diff = self.fresh_let(format!("(- {la} {lb})"));
                self.fresh_let(format!("(ite (< {diff} 0) (+ {diff} {modv}) {diff})"))
            }
            ExprKind::Neg(a) => {
                let la = self.emit_low_bits(*a, sw)?;
                let modv = Self::pow2_str(sw)?;
                self.fresh_let(format!("(ite (= {la} 0) 0 (- {modv} {la}))"))
            }
            ExprKind::Not(a) => {
                let la = self.emit_low_bits(*a, sw)?;
                let maxv = Self::mask_str(sw)?;
                self.fresh_let(format!("(- {maxv} {la})"))
            }
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => {
                let sc = self.emit(*cond)?;
                let lt = self.emit_low_bits(*then_val, sw)?;
                let le = self.emit_low_bits(*else_val, sw)?;
                self.fresh_let(format!("(ite {sc} {lt} {le})"))
            }
            _ => {
                let si = self.as_int(expr)?;
                let modv = Self::pow2_str(sw)?;
                self.fresh_let(format!("(mod {si} {modv})"))
            }
        };
        self.low_cache.insert((expr, sw), res.clone());
        Some(res)
    }

    fn emit(&mut self, expr: ExprId) -> Option<String> {
        if let Some(cached) = self.expr_cache.get(&expr) {
            return Some(cached.clone());
        }
        let w = self.m.width(expr);
        if w == 0 || w > 64 {
            return None;
        }
        let term = match &self.m.expr(expr).kind {
            ExprKind::Const(c) => {
                if w == 1 {
                    if c.is_zero() {
                        "false".to_string()
                    } else if c.to_u64() == Some(1) {
                        "true".to_string()
                    } else {
                        return None;
                    }
                } else {
                    c.to_u128()?.to_string()
                }
            }
            ExprKind::Signal(s) => {
                let s = *s;
                if let Some(cached) = self.comb_cache.get(&s) {
                    cached.clone()
                } else if let Some(&rhs) = self.comb_map.get(&s) {
                    if !self.visiting_sigs.insert(s) {
                        return None;
                    }
                    let val = self.emit(rhs)?;
                    self.visiting_sigs.remove(&s);
                    let bound = self.fresh_let(val);
                    self.comb_cache.insert(s, bound.clone());
                    bound
                } else {
                    if !self.sig_vars.contains_key(&s) && self.seen_inputs.insert(s) {
                        self.used_inputs.push(s);
                    }
                    self.sig_vars
                        .get(&s)
                        .cloned()
                        .unwrap_or_else(|| format!("v{}", s.0))
                }
            }
            ExprKind::Not(a) => {
                let sa = self.emit(*a)?;
                if w == 1 {
                    self.fresh_let(format!("(not {sa})"))
                } else {
                    let maxv = Self::mask_str(w)?;
                    self.fresh_let(format!("(- {maxv} {sa})"))
                }
            }
            ExprKind::Neg(a) => {
                let sa = self.emit(*a)?;
                if w == 1 {
                    sa
                } else {
                    let modv = Self::pow2_str(w)?;
                    self.fresh_let(format!("(ite (= {sa} 0) 0 (- {modv} {sa}))"))
                }
            }
            ExprKind::RedAnd(a) => {
                let sa = self.emit(*a)?;
                if self.m.width(*a) == 1 {
                    sa
                } else {
                    let maxv = Self::mask_str(self.m.width(*a))?;
                    self.fresh_let(format!("(= {sa} {maxv})"))
                }
            }
            ExprKind::RedOr(a) => {
                let sa = self.emit(*a)?;
                if self.m.width(*a) == 1 {
                    sa
                } else {
                    self.fresh_let(format!("(not (= {sa} 0))"))
                }
            }
            ExprKind::RedXor(a) => {
                if self.m.width(*a) == 1 {
                    self.emit(*a)?
                } else {
                    return None;
                }
            }
            ExprKind::Add(a, b) => {
                let sa = self.emit(*a)?;
                let sb = self.emit(*b)?;
                if w == 1 {
                    self.fresh_let(format!("(xor {sa} {sb})"))
                } else {
                    let modv = Self::pow2_str(w)?;
                    let sum = self.fresh_let(format!("(+ {sa} {sb})"));
                    self.fresh_let(format!("(ite (>= {sum} {modv}) (- {sum} {modv}) {sum})"))
                }
            }
            ExprKind::Sub(a, b) => {
                let sa = self.emit(*a)?;
                let sb = self.emit(*b)?;
                if w == 1 {
                    self.fresh_let(format!("(xor {sa} {sb})"))
                } else {
                    let modv = Self::pow2_str(w)?;
                    let diff = self.fresh_let(format!("(- {sa} {sb})"));
                    self.fresh_let(format!("(ite (< {diff} 0) (+ {diff} {modv}) {diff})"))
                }
            }
            ExprKind::And(a, b) => {
                if w == 1 {
                    let sa = self.emit(*a)?;
                    let sb = self.emit(*b)?;
                    self.fresh_let(format!("(and {sa} {sb})"))
                } else if let ExprKind::Const(c) = &self.m.expr(*b).kind {
                    let mval = c.to_u128()?;
                    if mval == 0 {
                        "0".to_string()
                    } else if (mval & (mval + 1)) == 0 {
                        let sa = self.emit(*a)?;
                        let modv = mval + 1;
                        self.fresh_let(format!("(mod {sa} {modv})"))
                    } else {
                        return None;
                    }
                } else if let ExprKind::Const(c) = &self.m.expr(*a).kind {
                    let mval = c.to_u128()?;
                    if mval == 0 {
                        "0".to_string()
                    } else if (mval & (mval + 1)) == 0 {
                        let sb = self.emit(*b)?;
                        let modv = mval + 1;
                        self.fresh_let(format!("(mod {sb} {modv})"))
                    } else {
                        return None;
                    }
                } else {
                    return None;
                }
            }
            ExprKind::Or(a, b) => {
                if w == 1 {
                    let sa = self.emit(*a)?;
                    let sb = self.emit(*b)?;
                    self.fresh_let(format!("(or {sa} {sb})"))
                } else {
                    return None;
                }
            }
            ExprKind::Xor(a, b) => {
                if w == 1 {
                    let sa = self.emit(*a)?;
                    let sb = self.emit(*b)?;
                    self.fresh_let(format!("(xor {sa} {sb})"))
                } else {
                    return None;
                }
            }
            ExprKind::Shl(a, b) => {
                let ExprKind::Const(c) = &self.m.expr(*b).kind else {
                    return None;
                };
                let sh = c.to_u64()?;
                if sh >= w as u64 {
                    if w == 1 {
                        "false".to_string()
                    } else {
                        "0".to_string()
                    }
                } else if sh == 0 {
                    self.emit(*a)?
                } else {
                    let sa = self.as_int(*a)?;
                    let mulv = 1u128 << (sh as u32);
                    let modv = Self::pow2_str(w)?;
                    let shifted = self.fresh_let(format!("(mod (* {sa} {mulv}) {modv})"));
                    if w == 1 {
                        self.fresh_let(format!("(= {shifted} 1)"))
                    } else {
                        shifted
                    }
                }
            }
            ExprKind::Lshr(a, b) => {
                let ExprKind::Const(c) = &self.m.expr(*b).kind else {
                    return None;
                };
                let sh = c.to_u64()?;
                if sh >= self.m.width(*a) as u64 {
                    if w == 1 {
                        "false".to_string()
                    } else {
                        "0".to_string()
                    }
                } else if sh == 0 {
                    self.emit(*a)?
                } else {
                    let sa = self.as_int(*a)?;
                    let divv = 1u128 << (sh as u32);
                    let shifted = self.fresh_let(format!("(div {sa} {divv})"));
                    if w == 1 {
                        self.fresh_let(format!("(= {shifted} 1)"))
                    } else {
                        shifted
                    }
                }
            }
            ExprKind::Eq(a, b) => {
                let sa = self.emit(*a)?;
                let sb = self.emit(*b)?;
                self.fresh_let(format!("(= {sa} {sb})"))
            }
            ExprKind::Ne(a, b) => {
                let sa = self.emit(*a)?;
                let sb = self.emit(*b)?;
                self.fresh_let(format!("(not (= {sa} {sb}))"))
            }
            ExprKind::Ult(a, b) => {
                let wa = self.m.width(*a);
                let sa = self.emit(*a)?;
                let sb = self.emit(*b)?;
                if wa == 1 {
                    self.fresh_let(format!("(and (not {sa}) {sb})"))
                } else {
                    self.fresh_let(format!("(< {sa} {sb})"))
                }
            }
            ExprKind::Ule(a, b) => {
                let wa = self.m.width(*a);
                let sa = self.emit(*a)?;
                let sb = self.emit(*b)?;
                if wa == 1 {
                    self.fresh_let(format!("(=> {sa} {sb})"))
                } else {
                    self.fresh_let(format!("(<= {sa} {sb})"))
                }
            }
            ExprKind::Slt(a, b) | ExprKind::Sle(a, b) => {
                let wa = self.m.width(*a);
                let is_lt = matches!(self.m.expr(expr).kind, ExprKind::Slt(_, _));
                if wa == 1 {
                    let sa = self.emit(*a)?;
                    let sb = self.emit(*b)?;
                    if is_lt {
                        self.fresh_let(format!("(and {sa} (not {sb}))"))
                    } else {
                        self.fresh_let(format!("(=> {sb} {sa})"))
                    }
                } else {
                    let sa = self.emit(*a)?;
                    let sb = self.emit(*b)?;
                    let msb = Self::pow2_str(wa - 1)?;
                    let modv = Self::pow2_str(wa)?;
                    let ssa = self.fresh_let(format!("(ite (>= {sa} {msb}) (- {sa} {modv}) {sa})"));
                    let ssb = self.fresh_let(format!("(ite (>= {sb} {msb}) (- {sb} {modv}) {sb})"));
                    let op = if is_lt { "<" } else { "<=" };
                    self.fresh_let(format!("({op} {ssa} {ssb})"))
                }
            }
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => {
                let sc = self.emit(*cond)?;
                let st = self.emit(*then_val)?;
                let se = self.emit(*else_val)?;
                self.fresh_let(format!("(ite {sc} {st} {se})"))
            }
            ExprKind::Zext { expr: inner, .. } => {
                if w == 1 {
                    self.emit(*inner)?
                } else {
                    self.as_int(*inner)?
                }
            }
            ExprKind::Sext {
                expr: inner,
                width: target_w,
            } => {
                let iw = self.m.width(*inner);
                if iw >= *target_w {
                    self.emit(*inner)?
                } else if iw == 1 {
                    let si = self.emit(*inner)?;
                    let maxv = Self::mask_str(*target_w)?;
                    self.fresh_let(format!("(ite {si} {maxv} 0)"))
                } else {
                    let si = self.emit(*inner)?;
                    let msb = Self::pow2_str(iw - 1)?;
                    let diff = ((1u128 << *target_w) - (1u128 << iw)).to_string();
                    self.fresh_let(format!("(ite (>= {si} {msb}) (+ {si} {diff}) {si})"))
                }
            }
            ExprKind::Slice {
                expr: inner,
                hi,
                lo,
            } => {
                let iw = self.m.width(*inner);
                if *lo == 0 && *hi + 1 == iw {
                    self.emit(*inner)?
                } else if *lo == 0 {
                    let v = self.emit_low_bits(*inner, *hi + 1)?;
                    if w == 1 {
                        self.fresh_let(format!("(= {v} 1)"))
                    } else {
                        v
                    }
                } else if *hi + 1 == iw {
                    let si = self.emit(*inner)?;
                    let divv = Self::pow2_str(*lo)?;
                    let v = self.fresh_let(format!("(div {si} {divv})"));
                    if w == 1 {
                        self.fresh_let(format!("(= {v} 1)"))
                    } else {
                        v
                    }
                } else {
                    let si = self.emit(*inner)?;
                    let divv = Self::pow2_str(*lo)?;
                    let modv = Self::pow2_str(w)?;
                    let v = self.fresh_let(format!("(mod (div {si} {divv}) {modv})"));
                    if w == 1 {
                        self.fresh_let(format!("(= {v} 1)"))
                    } else {
                        v
                    }
                }
            }
            ExprKind::Concat(parts) => {
                if parts.len() == 1 {
                    self.emit(parts[0])?
                } else {
                    let mut shift = w;
                    let mut terms = Vec::with_capacity(parts.len());
                    for &p in parts {
                        let pw = self.m.width(p);
                        shift -= pw;
                        let sp = self.as_int(p)?;
                        if shift == 0 {
                            terms.push(sp);
                        } else {
                            let scale = Self::pow2_str(shift)?;
                            terms.push(format!("(* {sp} {scale})"));
                        }
                    }
                    let sum = format!("(+ {})", terms.join(" "));
                    if w == 1 {
                        self.fresh_let(format!("(= {sum} 1)"))
                    } else {
                        self.fresh_let(sum)
                    }
                }
            }
            ExprKind::Mul(_, _)
            | ExprKind::UDiv(_, _)
            | ExprKind::SDiv(_, _)
            | ExprKind::UMod(_, _)
            | ExprKind::SMod(_, _)
            | ExprKind::Ashr(_, _)
            | ExprKind::MemRead { .. } => return None,
        };
        self.expr_cache.insert(expr, term.clone());
        Some(term)
    }
}

fn collect_horn_cone(
    m: &Module,
    comb_map: &HashMap<SignalId, ExprId>,
    ff_map: &HashMap<SignalId, &Ff>,
) -> (HashSet<SignalId>, bool) {
    let mut sigs = HashSet::new();
    let mut has_arith = false;
    let mut work = Vec::new();
    let mut visited = HashSet::new();
    for p in &m.properties {
        if matches!(p.kind, PropertyKind::Assert | PropertyKind::Assume) {
            work.push(p.en);
            work.push(p.cond);
        }
    }
    while let Some(e) = work.pop() {
        if !visited.insert(e) {
            continue;
        }
        let node = m.expr(e);
        if node.width >= 4
            && node.width <= 64
            && matches!(node.kind, ExprKind::Add(_, _) | ExprKind::Sub(_, _))
        {
            has_arith = true;
        }
        match &node.kind {
            ExprKind::Const(_) => {}
            ExprKind::Signal(s) => {
                if sigs.insert(*s) {
                    if let Some(&val) = comb_map.get(s) {
                        work.push(val);
                    }
                    if let Some(ff) = ff_map.get(s) {
                        work.push(ff.next);
                    }
                }
            }
            ExprKind::Not(a)
            | ExprKind::Neg(a)
            | ExprKind::RedAnd(a)
            | ExprKind::RedOr(a)
            | ExprKind::RedXor(a)
            | ExprKind::Slice { expr: a, .. }
            | ExprKind::Zext { expr: a, .. }
            | ExprKind::Sext { expr: a, .. }
            | ExprKind::MemRead { addr: a, .. } => work.push(*a),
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
                work.push(*a);
                work.push(*b);
            }
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => {
                work.push(*cond);
                work.push(*then_val);
                work.push(*else_val);
            }
            ExprKind::Concat(parts) => work.extend(parts.iter().copied()),
        }
    }
    (sigs, has_arith)
}

fn try_spacer_horn_prove(m: &Module, cancel: Option<Arc<CancelToken>>) -> Option<ProveOutcome> {
    if !m.mem_writes.is_empty()
        || !m.comb_mem_writes.is_empty()
        || m.ffs.is_empty()
        || m.ffs.len() > 256
    {
        return None;
    }
    let has_asserts = m.properties.iter().any(|p| p.kind == PropertyKind::Assert);
    if !has_asserts {
        return None;
    }

    let mut ff_map: HashMap<SignalId, &Ff> = HashMap::new();
    for ff in &m.ffs {
        if ff.async_reset.is_some() || ff_map.insert(ff.signal, ff).is_some() {
            return None;
        }
    }
    let mut comb_map: HashMap<SignalId, ExprId> = HashMap::new();
    for ca in &m.comb {
        if ff_map.contains_key(&ca.signal) || comb_map.insert(ca.signal, ca.value).is_some() {
            return None;
        }
    }

    let (needed_sigs, has_arith_counter) = collect_horn_cone(m, &comb_map, &ff_map);
    if !has_arith_counter {
        return None;
    }

    let mut state_sigs: Vec<SignalId> = Vec::new();
    let mut sig_vars: HashMap<SignalId, String> = HashMap::new();
    for s in &m.signals {
        if ff_map.contains_key(&s.id)
            || (s.kind == SignalKind::AnyConst && needed_sigs.contains(&s.id))
        {
            if s.width == 0 || s.width > 64 {
                return None;
            }
            sig_vars.insert(s.id, format!("v{}", s.id.0));
            state_sigs.push(s.id);
        }
    }
    if state_sigs.is_empty() {
        return None;
    }

    let mut ctx = LiaChContext {
        m,
        comb_map: &comb_map,
        sig_vars,
        used_inputs: Vec::new(),
        seen_inputs: HashSet::new(),
        expr_cache: HashMap::new(),
        comb_cache: HashMap::new(),
        low_cache: HashMap::new(),
        visiting_sigs: HashSet::new(),
        lets: Vec::new(),
        tmp_seq: 0,
    };

    let mut assume_terms = Vec::new();
    for p in &m.properties {
        if p.kind == PropertyKind::Assume {
            let en = ctx.emit(p.en)?;
            let cond = ctx.emit(p.cond)?;
            assume_terms.push(format!("(=> {en} {cond})"));
        }
    }
    let mut assert_terms = Vec::new();
    for p in &m.properties {
        if p.kind == PropertyKind::Assert {
            let en = ctx.emit(p.en)?;
            let cond = ctx.emit(p.cond)?;
            assert_terms.push(format!("(=> {en} {cond})"));
        }
    }
    let mut next_state_terms = Vec::with_capacity(state_sigs.len());
    for &sid in &state_sigs {
        if let Some(ff) = ff_map.get(&sid) {
            next_state_terms.push(ctx.emit(ff.next)?);
        } else {
            next_state_terms.push(format!("v{}", sid.0));
        }
    }

    for &isig in &ctx.used_inputs {
        let w = m.signal(isig).width;
        if w == 0 || w > 64 {
            return None;
        }
    }

    let mut smt = String::with_capacity(4096);
    smt.push_str("(set-logic HORN)\n");
    smt.push_str("(set-option :fp.engine spacer)\n");
    smt.push_str("(set-option :fp.spacer.global true)\n");

    let inv_sorts: Vec<&str> = state_sigs
        .iter()
        .map(|&sid| if m.signal(sid).width == 1 { "Bool" } else { "Int" })
        .collect();
    let _ = writeln!(smt, "(declare-fun Inv ({}) Bool)", inv_sorts.join(" "));

    let state_binders: Vec<String> = state_sigs
        .iter()
        .map(|&sid| {
            let sort = if m.signal(sid).width == 1 { "Bool" } else { "Int" };
            format!("(v{} {sort})", sid.0)
        })
        .collect();
    let state_args: Vec<String> = state_sigs.iter().map(|&sid| format!("v{}", sid.0)).collect();
    let state_bounds: Vec<String> = state_sigs
        .iter()
        .filter_map(|&sid| {
            let w = m.signal(sid).width;
            if w > 1 {
                let bound = (1u128 << w).to_string();
                Some(format!("(and (<= 0 v{}) (< v{} {bound}))", sid.0, sid.0))
            } else {
                None
            }
        })
        .collect();

    // 1. Init rule: FF initial values & unconstrained state bounds => Inv(state)
    let mut init_conds = Vec::new();
    for &sid in &state_sigs {
        let w = m.signal(sid).width;
        let bound_opt = ff_map.get(&sid).and_then(|ff| ff.init.as_ref());
        if let Some(c) = bound_opt {
            if w == 1 {
                if c.is_zero() {
                    init_conds.push(format!("(not v{})", sid.0));
                    continue;
                } else if c.to_u64() == Some(1) {
                    init_conds.push(format!("v{}", sid.0));
                    continue;
                }
            } else if let Some(val) = c.to_u128() {
                init_conds.push(format!("(= v{} {val})", sid.0));
                continue;
            }
        }
        if w > 1 {
            let bound = (1u128 << w).to_string();
            init_conds.push(format!("(and (<= 0 v{}) (< v{} {bound}))", sid.0, sid.0));
        }
    }
    let init_ante = if init_conds.is_empty() {
        "true".to_string()
    } else {
        format!("(and {})", init_conds.join(" "))
    };
    let _ = writeln!(
        smt,
        "(assert (forall ({}) (=> {init_ante} (Inv {}))))",
        state_binders.join(" "),
        state_args.join(" ")
    );

    let mut all_binders = state_binders.clone();
    let mut input_bounds = Vec::new();
    for &isig in &ctx.used_inputs {
        let w = m.signal(isig).width;
        let sort = if w == 1 { "Bool" } else { "Int" };
        all_binders.push(format!("(v{} {sort})", isig.0));
        if w > 1 {
            let bound = (1u128 << w).to_string();
            input_bounds.push(format!("(and (<= 0 v{}) (< v{} {bound}))", isig.0, isig.0));
        }
    }

    let mut trans_conds = Vec::new();
    trans_conds.push(format!("(Inv {})", state_args.join(" ")));
    trans_conds.extend(state_bounds.iter().cloned());
    trans_conds.extend(input_bounds.iter().cloned());
    trans_conds.extend(assume_terms.iter().cloned());

    let mut trans_body = format!(
        "(=> (and {}) (Inv {}))",
        trans_conds.join(" "),
        next_state_terms.join(" ")
    );
    for (lname, lrhs) in ctx.lets.iter().rev() {
        trans_body = format!("(let (({lname} {lrhs})) {trans_body})");
    }
    if all_binders.is_empty() {
        let _ = writeln!(smt, "(assert {trans_body})");
    } else {
        let _ = writeln!(smt, "(assert (forall ({}) {trans_body}))", all_binders.join(" "));
    }

    // 3. Safety query rule: Inv(state) /\ assumes /\ !asserts => false
    let mut query_conds = Vec::new();
    query_conds.push(format!("(Inv {})", state_args.join(" ")));
    query_conds.extend(state_bounds.iter().cloned());
    query_conds.extend(input_bounds.iter().cloned());
    query_conds.extend(assume_terms.iter().cloned());
    let assert_conj = if assert_terms.len() == 1 {
        assert_terms[0].clone()
    } else {
        format!("(and {})", assert_terms.join(" "))
    };
    query_conds.push(format!("(not {assert_conj})"));

    let mut query_body = format!("(=> (and {}) false)", query_conds.join(" "));
    for (lname, lrhs) in ctx.lets.iter().rev() {
        query_body = format!("(let (({lname} {lrhs})) {query_body})");
    }
    if all_binders.is_empty() {
        let _ = writeln!(smt, "(assert {query_body})");
    } else {
        let _ = writeln!(smt, "(assert (forall ({}) {query_body}))", all_binders.join(" "));
    }
    smt.push_str("(check-sat)\n");

    let z3_bin = resolve_solver_bin("z3");
    let seq = AIG_SEQ.fetch_add(1, Ordering::Relaxed);
    let smt_path = std::env::temp_dir().join(format!("vf_horn_{}_{seq}.smt2", std::process::id()));
    if fs::write(&smt_path, smt.as_bytes()).is_err() {
        return None;
    }

    let mut cmd = Command::new(&z3_bin);
    cmd.arg("-T:20").arg(&smt_path);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            let _ = fs::remove_file(&smt_path);
            return None;
        }
    };
    let mut child_stdout = child.stdout.take();
    let child_stderr = child.stderr.take();
    let child_slot = match &cancel {
        Some(tok) => {
            if tok.is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&smt_path);
                return None;
            }
            tok.register(child)
        }
        None => std::sync::Arc::new(std::sync::Mutex::new(Some(child))),
    };

    let mut stdout_buf = String::new();
    std::thread::scope(|s| {
        let err_h = s.spawn(|| {
            let mut sbuf = String::new();
            if let Some(mut err) = child_stderr {
                let _ = err.read_to_string(&mut sbuf);
            }
            sbuf
        });
        if let Some(mut out) = child_stdout.take() {
            let _ = out.read_to_string(&mut stdout_buf);
        }
        let _ = err_h.join();
    });
    if let Ok(mut guard) = child_slot.lock() {
        if let Some(mut c) = guard.take() {
            let _ = c.wait();
        }
    }
    let _ = fs::remove_file(&smt_path);

    if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
        return None;
    }
    if stdout_buf.lines().any(|l| l.trim() == "sat") {
        Some(ProveOutcome::Proved { k: 0 })
    } else {
        None
    }
}

fn run_pdr_single(
    m: &Module,
    cfg: &PdrConfig,
    cancel: Option<Arc<CancelToken>>,
) -> Result<ProveOutcome> {
    run_pdr_single_inner(m, cfg, cancel, true)
}

fn run_pdr_single_inner(
    m: &Module,
    cfg: &PdrConfig,
    cancel: Option<Arc<CancelToken>>,
    reconstruct_trace: bool,
) -> Result<ProveOutcome> {
    let has_asserts = m.properties.iter().any(|p| p.kind == PropertyKind::Assert);
    if !has_asserts {
        return Ok(ProveOutcome::Proved { k: 0 });
    }
    if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
        return Ok(ProveOutcome::Unknown { max_k: 0 });
    }

    let pdr_t0 = std::time::Instant::now();
    let aig = bitblast_to_aig(m)?;
    if cfg.strategy == PdrStrategy::Interpolation && aig.latches.is_empty() {
        return Ok(ProveOutcome::Unknown { max_k: 0 });
    }
    let bytes = aig.to_binary_aig();
    vf_ir::log::verbose(
        "pdr",
        format_args!(
            "AIGER bit-blasted `{}` ({:?}): {} inputs, {} latches, {} outputs ({} bytes, {:.1} ms)",
            m.name,
            cfg.strategy,
            aig.num_inputs,
            aig.latches.len(),
            aig.bad_outputs.len(),
            bytes.len(),
            pdr_t0.elapsed().as_secs_f64() * 1000.0
        ),
    );

    if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
        return Ok(ProveOutcome::Unknown { max_k: 0 });
    }

    let tmp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let seq = AIG_SEQ.fetch_add(1, Ordering::Relaxed);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let aig_path = tmp_dir.join(format!("veloformal_abc_{pid}_{ts}_{seq}.aig"));
    fs::write(&aig_path, &bytes)
        .with_context(|| format!("failed to write temp AIGER file {}", aig_path.display()))?;

    let engine_script = match cfg.strategy {
        PdrStrategy::PdrSimplified => {
            if aig.latches.is_empty() {
                "strash; dc2; pdr"
            } else {
                "strash; scleanup; dc2; scorr -C 500; dc2; pdr"
            }
        }
        PdrStrategy::PdrRaw => "pdr",
        PdrStrategy::Interpolation => {
            // ABC's `int` requires a single-output miter; fold multi-PO miters via `orpos`
            // so `int -k` never silently checks only PO 0!
            if aig.bad_outputs.len() > 1 {
                "orpos; strash; dc2; int -k"
            } else {
                "strash; dc2; int -k"
            }
        }
    };
    let abc_cmd = format!("read_aiger \"{}\"; {engine_script}", aig_path.display());
    vf_ir::log::debug(
        "pdr",
        format_args!("running `{} -c '{}'`", cfg.abc_bin, abc_cmd),
    );

    let mut child = match Command::new(&cfg.abc_bin)
        .args(["-c", &abc_cmd])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = fs::remove_file(&aig_path);
            return Err(e).with_context(|| format!("failed to run ABC binary '{}'", cfg.abc_bin));
        }
    };

    let mut child_stdout = child.stdout.take();
    let mut child_stderr = child.stderr.take();
    let child_slot = match &cancel {
        Some(tok) => tok.register(child),
        None => Arc::new(std::sync::Mutex::new(Some(child))),
    };

    let mut stdout_buf = String::new();
    let mut stderr_buf = String::new();
    std::thread::scope(|s| {
        let err_handle = s.spawn(|| {
            let mut sbuf = String::new();
            if let Some(mut err) = child_stderr.take() {
                let _ = err.read_to_string(&mut sbuf);
            }
            sbuf
        });
        if let Some(mut out) = child_stdout.take() {
            let _ = out.read_to_string(&mut stdout_buf);
        }
        stderr_buf = err_handle.join().unwrap_or_default();
    });

    let status = if let Ok(mut guard) = child_slot.lock() {
        guard.take().and_then(|mut c| c.wait().ok())
    } else {
        None
    };
    let _ = fs::remove_file(&aig_path);

    if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
        return Ok(ProveOutcome::Unknown { max_k: 0 });
    }

    let combined = format!("{stdout_buf}\n{stderr_buf}");

    if combined.contains("Property proved.") {
        vf_ir::log::verbose(
            "pdr",
            format_args!(
                "ABC {:?} -> PROVED ({:.1} ms)",
                cfg.strategy,
                pdr_t0.elapsed().as_secs_f64() * 1000.0
            ),
        );
        return Ok(ProveOutcome::Proved { k: 0 });
    }

    if let Some((out_idx, frame)) = parse_abc_cex(&combined) {
        let prop_name = aig
            .bad_outputs
            .get(out_idx)
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| format!("assert_{out_idx}"));
        if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            return Ok(ProveOutcome::Unknown { max_k: 0 });
        }
        if !reconstruct_trace {
            return Ok(ProveOutcome::Fail {
                property: prop_name,
                step: frame,
                trace: Vec::new(),
            });
        }
        // Reconstruct a clean word-level trace via BMC up to exact frame + 1.
        let bmc = run_bmc(
            m,
            &BmcConfig {
                depth: frame + 1,
                solver: cfg.smt_solver.clone(),
                skip: 0,
                append: 0,
            },
        )?;
        match bmc {
            BmcOutcome::Fail {
                property,
                step,
                trace,
            } => {
                return Ok(ProveOutcome::Fail {
                    property,
                    step,
                    trace,
                });
            }
            _ => {
                return Ok(ProveOutcome::Fail {
                    property: prop_name,
                    step: frame,
                    trace: Vec::new(),
                });
            }
        }
    }

    if combined.contains("Does not work for combinational networks") {
        return Ok(ProveOutcome::Unknown { max_k: 0 });
    }

    if let Some(st) = status {
        if !st.success() {
            bail!("ABC ({engine_script}) failed:\n{combined}");
        }
    }

    Ok(ProveOutcome::Unknown { max_k: 0 })
}

fn parse_abc_cex(text: &str) -> Option<(usize, usize)> {
    // ABC prints: `Output 0 of miter "..." was asserted in frame 5.  Time = 0.02 sec`
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Output ") {
            let mut parts = rest.split_whitespace();
            let out_idx: usize = parts.next()?.parse().ok()?;
            if let Some(pos) = line.find("in frame ") {
                let frame_tok = line[pos + "in frame ".len()..]
                    .split_whitespace()
                    .next()?
                    .trim_end_matches('.');
                let frame: usize = frame_tok.parse().ok()?;
                return Some((out_idx, frame));
            }
        }
    }
    None
}
