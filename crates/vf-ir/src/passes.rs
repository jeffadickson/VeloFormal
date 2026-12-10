use crate::{
    ClockEdge, ClockSpec, CombAssign, ConstBits, ExprId, ExprKind, Ff, Module, PropertyKind,
    SignalId, SignalKind,
};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChformalAction {
    Remove,
    Assert2Assume,
    Assume2Assert,
    Cover2Assert,
    Live2Fair,
    Fair2Live,
}

/// Yosys `chformal` equivalent: remove or transform formal properties on a `Module`.
pub fn chformal(m: &mut Module, filter: Option<PropertyKind>, action: ChformalAction) {
    let matches_filter = |kind: PropertyKind| filter.map_or(true, |f| f == kind);
    match action {
        ChformalAction::Remove => {
            m.properties.retain(|p| !matches_filter(p.kind));
        }
        ChformalAction::Assert2Assume => {
            for p in &mut m.properties {
                if p.kind == PropertyKind::Assert && matches_filter(p.kind) {
                    p.kind = PropertyKind::Assume;
                }
            }
        }
        ChformalAction::Assume2Assert => {
            for p in &mut m.properties {
                if p.kind == PropertyKind::Assume && matches_filter(p.kind) {
                    p.kind = PropertyKind::Assert;
                }
            }
        }
        ChformalAction::Cover2Assert => {
            for p in &mut m.properties {
                if p.kind == PropertyKind::Cover && matches_filter(p.kind) {
                    p.kind = PropertyKind::Assert;
                }
            }
        }
        ChformalAction::Live2Fair => {
            for p in &mut m.properties {
                if p.kind == PropertyKind::Live && matches_filter(p.kind) {
                    p.kind = PropertyKind::Fair;
                }
            }
        }
        ChformalAction::Fair2Live => {
            for p in &mut m.properties {
                if p.kind == PropertyKind::Fair && matches_filter(p.kind) {
                    p.kind = PropertyKind::Live;
                }
            }
        }
    }
}

/// Extended Yosys `chformal` supporting multiple kind filters and optional hierarchical prefix selection.
pub fn chformal_multi(
    m: &mut Module,
    filters: &[PropertyKind],
    prefix: Option<&str>,
    action: ChformalAction,
) {
    let matches = |p: &crate::Property| {
        let kind_ok = filters.is_empty() || filters.contains(&p.kind);
        let scope_ok = prefix.map_or(true, |pre| {
            p.name.starts_with(pre)
                || p.name.contains(&format!("{pre}."))
                || p.source.as_deref().is_some_and(|s| s.starts_with(pre))
        });
        kind_ok && scope_ok
    };
    match action {
        ChformalAction::Remove => {
            m.properties.retain(|p| !matches(p));
        }
        ChformalAction::Assert2Assume => {
            for p in &mut m.properties {
                if p.kind == PropertyKind::Assert && matches(p) {
                    p.kind = PropertyKind::Assume;
                }
            }
        }
        ChformalAction::Assume2Assert => {
            for p in &mut m.properties {
                if p.kind == PropertyKind::Assume && matches(p) {
                    p.kind = PropertyKind::Assert;
                }
            }
        }
        ChformalAction::Cover2Assert => {
            for p in &mut m.properties {
                if p.kind == PropertyKind::Cover && matches(p) {
                    p.kind = PropertyKind::Assert;
                }
            }
        }
        ChformalAction::Live2Fair => {
            for p in &mut m.properties {
                if p.kind == PropertyKind::Live && matches(p) {
                    p.kind = PropertyKind::Fair;
                }
            }
        }
        ChformalAction::Fair2Live => {
            for p in &mut m.properties {
                if p.kind == PropertyKind::Fair && matches(p) {
                    p.kind = PropertyKind::Live;
                }
            }
        }
    }
}

/// Yosys `async2sync` equivalent: convert asynchronous-reset flip-flops into synchronous
/// FFs plus a combinational reset-override output mux so synchronous formal engines see
/// asynchronous reset immediately in the same step.
pub fn async2sync(m: &mut Module) {
    let mut new_ffs = Vec::with_capacity(m.ffs.len());
    let mut new_comb = Vec::new();
    let old_ffs = std::mem::take(&mut m.ffs);

    for mut ff in old_ffs {
        if let Some(arst) = ff.async_reset.take() {
            let orig_sig = ff.signal;
            let s = m.signal(orig_sig).clone();
            let q_reg_name = format!("$async2sync_q_{}", s.name);
            let q_reg = m.add_signal(q_reg_name, s.width, s.signed, SignalKind::Reg);
            m.signal_mut(q_reg).init = ff.init.clone();

            // If `arst.reset_val` references `orig_sig` (e.g. partial async reset where only
            // some slices are reset and others hold their previous FF value), rewrite `orig_sig`
            // to `q_reg` so `orig_sig = mux(arst.cond, reset_val, q_reg)` never forms a self-loop.
            let mut subst_cache = HashMap::new();
            let reset_val = subst_signal_id(m, arst.reset_val, orig_sig, q_reg, &mut subst_cache);
            // Effective current value of `orig_sig`: if async reset is active NOW, `reset_val`, else `q_reg`.
            // Mark `orig_sig` as a combinational wire (no longer a Reg with stale init).
            if m.signal(orig_sig).kind == SignalKind::Reg {
                m.signal_mut(orig_sig).kind = SignalKind::Wire;
            }
            m.signal_mut(orig_sig).init = None;
            let q_reg_e = m.sig_expr(q_reg);
            let effective_val = m.mux(arst.cond, reset_val, q_reg_e);
            new_comb.push(CombAssign {
                signal: orig_sig,
                value: effective_val,
            });
            // On next clock edge, `q_reg` captures `reset_val` if reset active else `ff.next`.
            let next_val = m.mux(arst.cond, reset_val, ff.next);
            new_ffs.push(Ff {
                signal: q_reg,
                next: next_val,
                init: ff.init,
                clock: ff.clock,
                async_reset: None,
            });
        } else {
            new_ffs.push(ff);
        }
    }

    m.ffs = new_ffs;
    m.comb.extend(new_comb);
    let _ = m.topo_sort_comb();
}

fn subst_signal_id(
    m: &mut Module,
    expr: ExprId,
    from: SignalId,
    to: SignalId,
    cache: &mut HashMap<ExprId, ExprId>,
) -> ExprId {
    if let Some(&res) = cache.get(&expr) {
        return res;
    }
    let node = m.expr(expr).clone();
    let w = node.width;
    let res = match node.kind {
        ExprKind::Const(_) => expr,
        ExprKind::Signal(s) => {
            if s == from {
                m.sig_expr(to)
            } else {
                expr
            }
        }
        ExprKind::Not(a) => {
            let na = subst_signal_id(m, a, from, to, cache);
            if na == a { expr } else { m.intern(w, ExprKind::Not(na)) }
        }
        ExprKind::Neg(a) => {
            let na = subst_signal_id(m, a, from, to, cache);
            if na == a { expr } else { m.intern(w, ExprKind::Neg(na)) }
        }
        ExprKind::RedAnd(a) => {
            let na = subst_signal_id(m, a, from, to, cache);
            if na == a { expr } else { m.intern(w, ExprKind::RedAnd(na)) }
        }
        ExprKind::RedOr(a) => {
            let na = subst_signal_id(m, a, from, to, cache);
            if na == a { expr } else { m.intern(w, ExprKind::RedOr(na)) }
        }
        ExprKind::RedXor(a) => {
            let na = subst_signal_id(m, a, from, to, cache);
            if na == a { expr } else { m.intern(w, ExprKind::RedXor(na)) }
        }
        ExprKind::Slice { expr: a, hi, lo } => {
            let na = subst_signal_id(m, a, from, to, cache);
            if na == a { expr } else { m.slice(na, hi, lo) }
        }
        ExprKind::Zext { expr: a, width: tw } => {
            let na = subst_signal_id(m, a, from, to, cache);
            if na == a { expr } else { m.intern(w, ExprKind::Zext { expr: na, width: tw }) }
        }
        ExprKind::Sext { expr: a, width: tw } => {
            let na = subst_signal_id(m, a, from, to, cache);
            if na == a { expr } else { m.intern(w, ExprKind::Sext { expr: na, width: tw }) }
        }
        ExprKind::MemRead { mem, addr } => {
            let na = subst_signal_id(m, addr, from, to, cache);
            if na == addr { expr } else { m.intern(w, ExprKind::MemRead { mem, addr: na }) }
        }
        ExprKind::Add(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Add),
        ExprKind::Sub(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Sub),
        ExprKind::Mul(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Mul),
        ExprKind::UDiv(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::UDiv),
        ExprKind::SDiv(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::SDiv),
        ExprKind::UMod(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::UMod),
        ExprKind::SMod(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::SMod),
        ExprKind::And(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::And),
        ExprKind::Or(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Or),
        ExprKind::Xor(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Xor),
        ExprKind::Shl(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Shl),
        ExprKind::Lshr(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Lshr),
        ExprKind::Ashr(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Ashr),
        ExprKind::Eq(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Eq),
        ExprKind::Ne(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Ne),
        ExprKind::Ult(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Ult),
        ExprKind::Ule(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Ule),
        ExprKind::Slt(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Slt),
        ExprKind::Sle(a, b) => subst_bin_sig(m, expr, w, a, b, from, to, cache, ExprKind::Sle),
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            let nc = subst_signal_id(m, cond, from, to, cache);
            let nt = subst_signal_id(m, then_val, from, to, cache);
            let ne = subst_signal_id(m, else_val, from, to, cache);
            if nc == cond && nt == then_val && ne == else_val {
                expr
            } else {
                m.mux(nc, nt, ne)
            }
        }
        ExprKind::Concat(parts) => {
            let mut changed = false;
            let mut np = Vec::with_capacity(parts.len());
            for p in parts {
                let r = subst_signal_id(m, p, from, to, cache);
                if r != p {
                    changed = true;
                }
                np.push(r);
            }
            if !changed { expr } else { m.concat(np) }
        }
    };
    cache.insert(expr, res);
    res
}

#[allow(clippy::too_many_arguments)]
fn subst_bin_sig(
    m: &mut Module,
    orig: ExprId,
    w: u32,
    a: ExprId,
    b: ExprId,
    from: SignalId,
    to: SignalId,
    cache: &mut HashMap<ExprId, ExprId>,
    ctor: fn(ExprId, ExprId) -> ExprKind,
) -> ExprId {
    let na = subst_signal_id(m, a, from, to, cache);
    let nb = subst_signal_id(m, b, from, to, cache);
    if na == a && nb == b {
        orig
    } else {
        m.intern(w, ctor(na, nb))
    }
}

/// Yosys `clk2fflogic` / `multiclock` equivalent: lower flip-flops and memory writes with
/// explicit clock signals/edges into a single global-step transition system that updates
/// each register only on its declared clock edge (`posedge` = `!past(clk) && clk`,
/// `negedge` = `past(clk) && !clk`).
pub fn clk2fflogic(m: &mut Module) {
    // Collect distinct clock signals used across FFs, memory writes, and clocked properties,
    // normalizing hierarchical clock port aliases to their root signals up front.
    let mut raw_clks: Vec<SignalId> = Vec::new();
    for ff in &m.ffs {
        if let Some(c) = ff.clock {
            raw_clks.push(c.signal);
        }
    }
    for mw in &m.mem_writes {
        if let Some(c) = mw.clock {
            raw_clks.push(c.signal);
        }
    }
    for c in m.prop_clocks.values() {
        raw_clks.push(c.signal);
    }
    let mut alias_map: HashMap<SignalId, SignalId> = HashMap::new();
    let mut clk_sigs: HashSet<SignalId> = HashSet::new();
    for sig in raw_clks {
        let root = *alias_map
            .entry(sig)
            .or_insert_with(|| resolve_signal_alias(m, sig));
        clk_sigs.insert(root);
    }
    if clk_sigs.is_empty() {
        return;
    }
    for ff in &mut m.ffs {
        if let Some(c) = &mut ff.clock {
            c.signal = alias_map[&c.signal];
        }
    }
    for mw in &mut m.mem_writes {
        if let Some(c) = &mut mw.clock {
            c.signal = alias_map[&c.signal];
        }
    }
    for c in m.prop_clocks.values_mut() {
        c.signal = alias_map[&c.signal];
    }

    // Gate edge detection with `!initstate` so cycle 0 never fires a spurious edge before `d_reg` samples.
    let init_sig = m.add_signal("$clk2ff_init", 1, false, SignalKind::Reg);
    m.signal_mut(init_sig).init = Some(ConstBits::one(1));
    let init_e = m.sig_expr(init_sig);
    let not_init = m.not(init_e);
    let zero_b = m.c_bool(false);

    // Create a `$prev_clk_<name>` state register and edge-detect expressions for each clock.
    let mut past_clk_map: HashMap<SignalId, SignalId> = HashMap::new();
    let mut edge_exprs: HashMap<ClockSpec, ExprId> = HashMap::new();
    let mut sorted_clks: Vec<SignalId> = clk_sigs.into_iter().collect();
    sorted_clks.sort_by_key(|s| s.0);

    let mut clk_ffs = vec![Ff {
        signal: init_sig,
        next: zero_b,
        init: Some(ConstBits::one(1)),
        clock: None,
        async_reset: None,
    }];
    for clk in sorted_clks {
        let cname = m.signal(clk).name.clone();
        let prev_sig = m.add_signal(format!("$clk2ff_prev_{cname}"), 1, false, SignalKind::Reg);
        m.signal_mut(prev_sig).init = Some(ConstBits::zero(1));
        let clk_e = m.sig_expr(clk);
        let prev_e = m.sig_expr(prev_sig);
        clk_ffs.push(Ff {
            signal: prev_sig,
            next: clk_e,
            init: Some(ConstBits::zero(1)),
            clock: None,
            async_reset: None,
        });
        past_clk_map.insert(clk, prev_sig);

        let not_prev = m.not(prev_e);
        let not_clk = m.not(clk_e);
        let raw_posedge = m.intern(1, ExprKind::And(not_prev, clk_e));
        let raw_negedge = m.intern(1, ExprKind::And(prev_e, not_clk));
        let posedge = m.intern(1, ExprKind::And(not_init, raw_posedge));
        let negedge = m.intern(1, ExprKind::And(not_init, raw_negedge));
        edge_exprs.insert(
            ClockSpec {
                signal: clk,
                edge: ClockEdge::PosEdge,
            },
            posedge,
        );
        edge_exprs.insert(
            ClockSpec {
                signal: clk,
                edge: ClockEdge::NegEdge,
            },
            negedge,
        );
    }

    // Exact Yosys `clk2fflogic` lowering for each clocked FF:
    //   `q_reg <= q` (holds previous value & latches async reset immediately)
    //   `d_reg <= d` (samples D-input just before the clock edge)
    //   `q = arst ? rst_val : (edge ? d_reg : q_reg)` (updates on the exact same tick as `$rose/$fell(clk)`)
    let old_ffs = std::mem::take(&mut m.ffs);
    let mut new_ffs = Vec::with_capacity(old_ffs.len() * 2 + clk_ffs.len());
    let mut new_comb = Vec::new();
    for mut ff in old_ffs {
        if let Some(cspec) = ff.clock.take() {
            let edge = edge_exprs[&cspec];
            let orig_sig = ff.signal;
            let s = m.signal(orig_sig).clone();
            let q_reg = m.add_signal(
                format!("$clk2ff_q_{}", s.name),
                s.width,
                s.signed,
                SignalKind::Reg,
            );
            m.signal_mut(q_reg).init = ff.init.clone();
            let d_reg = m.add_signal(
                format!("$clk2ff_d_{}", s.name),
                s.width,
                s.signed,
                SignalKind::Reg,
            );
            m.signal_mut(d_reg).init = ff.init.clone();

            let q_reg_e = m.sig_expr(q_reg);
            let d_reg_e = m.sig_expr(d_reg);
            let synced_q = m.mux(edge, d_reg_e, q_reg_e);
            let effective_q = if let Some(arst) = ff.async_reset.take() {
                // Rewrite self-references to `orig_sig` in partial async reset values to `q_reg`
                // so `orig_sig = mux(arst.cond, reset_val, synced_q)` never forms a self-loop.
                let mut subst_cache = HashMap::new();
                let rval = subst_signal_id(m, arst.reset_val, orig_sig, q_reg, &mut subst_cache);
                m.mux(arst.cond, rval, synced_q)
            } else {
                synced_q
            };
            if m.signal(orig_sig).kind == SignalKind::Reg {
                m.signal_mut(orig_sig).kind = SignalKind::Wire;
            }
            m.signal_mut(orig_sig).init = None;
            new_comb.push(CombAssign {
                signal: orig_sig,
                value: effective_q,
            });
            let orig_e = m.sig_expr(orig_sig);
            new_ffs.push(Ff {
                signal: q_reg,
                next: orig_e,
                init: ff.init.clone(),
                clock: None,
                async_reset: None,
            });
            new_ffs.push(Ff {
                signal: d_reg,
                next: ff.next,
                init: ff.init,
                clock: None,
                async_reset: None,
            });
        } else {
            new_ffs.push(ff);
        }
    }
    new_ffs.extend(clk_ffs);
    m.ffs = new_ffs;
    m.comb.extend(new_comb);
    let _ = m.topo_sort_comb();

    // Pre-edge sample clocked memory write ports (`addr`, `data`, `enable`) into `d_reg` FFs
    // just like clocked FFs, so memory writes capture pre-edge values aligned with FF updates!
    let old_mws = std::mem::take(&mut m.mem_writes);
    let mut new_mws = Vec::with_capacity(old_mws.len());
    for (wi, mut mw) in old_mws.into_iter().enumerate() {
        if let Some(cspec) = mw.clock.take() {
            let edge = edge_exprs[&cspec];
            let aw = m.width(mw.addr);
            let dw = m.width(mw.data);
            let d_addr = m.add_signal(format!("$clk2ff_mw_addr_{wi}"), aw, false, SignalKind::Reg);
            let d_data = m.add_signal(format!("$clk2ff_mw_data_{wi}"), dw, false, SignalKind::Reg);
            let d_en = m.add_signal(format!("$clk2ff_mw_en_{wi}"), 1, false, SignalKind::Reg);
            m.signal_mut(d_en).init = Some(ConstBits::zero(1));
            m.ffs.push(Ff {
                signal: d_addr,
                next: mw.addr,
                init: None,
                clock: None,
                async_reset: None,
            });
            m.ffs.push(Ff {
                signal: d_data,
                next: mw.data,
                init: None,
                clock: None,
                async_reset: None,
            });
            m.ffs.push(Ff {
                signal: d_en,
                next: mw.enable,
                init: Some(ConstBits::zero(1)),
                clock: None,
                async_reset: None,
            });
            let d_en_e = m.sig_expr(d_en);
            mw.addr = m.sig_expr(d_addr);
            mw.data = m.sig_expr(d_data);
            mw.enable = m.logic_and(edge, d_en_e);
        }
        new_mws.push(mw);
    }
    m.mem_writes = new_mws;

    // Gate each clocked formal property's enable with its declared clock edge.
    let prop_clocks = std::mem::take(&mut m.prop_clocks);
    if !prop_clocks.is_empty() {
        let old_props = std::mem::take(&mut m.properties);
        let mut new_props = Vec::with_capacity(old_props.len());
        for mut prop in old_props {
            if let Some(&cspec) = prop_clocks.get(&prop.name) {
                if let Some(&edge) = edge_exprs.get(&cspec) {
                    prop.en = m.logic_and(edge, prop.en);
                }
            }
            new_props.push(prop);
        }
        m.properties = new_props;
    }
}

/// Returns true if the module uses more than one distinct clock signal/edge across its FFs.
/// Resolve simple combinational alias chains (`wire a = b;`) to their root signal.
pub fn resolve_signal_alias(m: &Module, mut sig: SignalId) -> SignalId {
    for _ in 0..32 {
        if let Some(ca) = m.comb.iter().find(|c| c.signal == sig) {
            if let ExprKind::Signal(next) = m.expr(ca.value).kind {
                if next != sig {
                    sig = next;
                    continue;
                }
            }
        }
        break;
    }
    sig
}

pub fn has_multiple_clocks(m: &Module) -> bool {
    let mut seq_clocks: HashSet<ClockSpec> = HashSet::new();
    for ff in &m.ffs {
        if let Some(mut c) = ff.clock {
            c.signal = resolve_signal_alias(m, c.signal);
            seq_clocks.insert(c);
        }
    }
    for mw in &m.mem_writes {
        if let Some(mut c) = mw.clock {
            c.signal = resolve_signal_alias(m, c.signal);
            seq_clocks.insert(c);
        }
    }
    if seq_clocks.len() > 1 {
        return true;
    }
    let mut all_clocks = seq_clocks.clone();
    let single_seq = seq_clocks.iter().next().copied();
    for prop in &m.properties {
        if let Some(&c_orig) = m.prop_clocks.get(&prop.name) {
            let mut c = c_orig;
            c.signal = resolve_signal_alias(m, c.signal);
            if let Some(sc) = single_seq {
                if prop.kind == crate::PropertyKind::Assume
                    && c.signal == sc.signal
                    && c.edge != sc.edge
                {
                    continue;
                }
            }
            all_clocks.insert(c);
        }
    }
    all_clocks.len() > 1
}

/// In single-clock synchronous mode (when `clk2fflogic` is not run), every formal step
/// represents the module's sole sequential clock edge. Disable opposite-edge assumptions
/// on that same clock signal so they are not falsely evaluated at the active clock edge.
pub fn sync_single_clock_props(m: &mut Module) {
    if m.prop_clocks.is_empty() {
        return;
    }
    let mut seq_clocks: HashSet<ClockSpec> = HashSet::new();
    for ff in &m.ffs {
        if let Some(mut c) = ff.clock {
            c.signal = resolve_signal_alias(m, c.signal);
            seq_clocks.insert(c);
        }
    }
    for mw in &m.mem_writes {
        if let Some(mut c) = mw.clock {
            c.signal = resolve_signal_alias(m, c.signal);
            seq_clocks.insert(c);
        }
    }
    let prop_clocks = std::mem::take(&mut m.prop_clocks);
    if seq_clocks.len() == 1 {
        let sc = *seq_clocks.iter().next().unwrap();
        let zero_b = m.c_bool(false);
        let resolved: HashMap<String, ClockSpec> = prop_clocks
            .into_iter()
            .map(|(k, mut c)| {
                c.signal = resolve_signal_alias(m, c.signal);
                (k, c)
            })
            .collect();
        for prop in &mut m.properties {
            if prop.kind == crate::PropertyKind::Assume {
                if let Some(&c) = resolved.get(&prop.name) {
                    if c.signal == sc.signal && c.edge != sc.edge {
                        prop.en = zero_b;
                    }
                }
            }
        }
    }
}

/// Cone-of-Influence (COI) reduction pass: prune combinational assigns, flip-flops, and
/// memory writes that cannot affect any active formal property (Assert/Assume/Cover/Live/Fair).
pub fn coi_prune(m: &mut Module) {
    if m.properties.is_empty() {
        return;
    }

    let comb_map: HashMap<SignalId, ExprId> = m.comb.iter().map(|c| (c.signal, c.value)).collect();
    let ff_map: HashMap<SignalId, &Ff> = m.ffs.iter().map(|f| (f.signal, f)).collect();

    let mut needed_sigs: HashSet<SignalId> = HashSet::new();
    let mut needed_mems: HashSet<crate::MemId> = HashSet::new();
    let mut work_exprs: Vec<ExprId> = Vec::new();
    let mut visited_exprs: HashSet<ExprId> = HashSet::new();

    for p in &m.properties {
        work_exprs.push(p.cond);
        work_exprs.push(p.en);
        if let Some(cspec) = m.prop_clocks.get(&p.name) {
            if needed_sigs.insert(cspec.signal) {
                if let Some(&val) = comb_map.get(&cspec.signal) {
                    work_exprs.push(val);
                }
                if let Some(ff) = ff_map.get(&cspec.signal) {
                    work_exprs.push(ff.next);
                }
            }
        }
    }

    while let Some(e) = work_exprs.pop() {
        if !visited_exprs.insert(e) {
            continue;
        }
        match &m.expr(e).kind {
            ExprKind::Const(_) => {}
            ExprKind::Signal(s) => {
                if needed_sigs.insert(*s) {
                    if let Some(&val) = comb_map.get(s) {
                        work_exprs.push(val);
                    }
                    if let Some(ff) = ff_map.get(s) {
                        work_exprs.push(ff.next);
                        if let Some(ar) = &ff.async_reset {
                            work_exprs.push(ar.cond);
                            work_exprs.push(ar.reset_val);
                        }
                        if let Some(cspec) = ff.clock {
                            if needed_sigs.insert(cspec.signal) {
                                if let Some(&cval) = comb_map.get(&cspec.signal) {
                                    work_exprs.push(cval);
                                }
                                if let Some(cff) = ff_map.get(&cspec.signal) {
                                    work_exprs.push(cff.next);
                                }
                            }
                        }
                    }
                }
            }
            ExprKind::MemRead { mem, addr } => {
                work_exprs.push(*addr);
                if needed_mems.insert(*mem) {
                    for mw in m
                        .mem_writes
                        .iter()
                        .chain(m.comb_mem_writes.iter())
                        .filter(|w| w.mem == *mem)
                    {
                        work_exprs.push(mw.addr);
                        work_exprs.push(mw.data);
                        work_exprs.push(mw.enable);
                        if let Some(cspec) = mw.clock {
                            if needed_sigs.insert(cspec.signal) {
                                if let Some(&cval) = comb_map.get(&cspec.signal) {
                                    work_exprs.push(cval);
                                }
                                if let Some(cff) = ff_map.get(&cspec.signal) {
                                    work_exprs.push(cff.next);
                                }
                            }
                        }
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
            | ExprKind::Sext { expr: a, .. } => work_exprs.push(*a),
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
                work_exprs.push(*a);
                work_exprs.push(*b);
            }
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => {
                work_exprs.push(*cond);
                work_exprs.push(*then_val);
                work_exprs.push(*else_val);
            }
            ExprKind::Concat(parts) => work_exprs.extend(parts.iter().copied()),
        }
    }

    m.comb.retain(|c| needed_sigs.contains(&c.signal));
    m.ffs.retain(|f| needed_sigs.contains(&f.signal));
    m.mem_writes.retain(|w| needed_mems.contains(&w.mem));
    m.comb_mem_writes.retain(|w| needed_mems.contains(&w.mem));
}

/// Assume-guarantee blackboxing pass: abstracts every signal driven inside submodule instance
/// `instance_prefix` (e.g. `u_alu`) into unconstrained `AnySeq` values (freeing the parent proof
/// from bit-blasting the submodule's internals), while optionally promoting submodule assertions
/// into assumptions (after the submodule has been proved separately with a ProofCertificate!).
pub fn blackbox_instance(m: &mut Module, instance_prefix: &str, promote_asserts_to_assumes: bool) -> usize {
    let prefix_dot = if instance_prefix.ends_with('.') {
        instance_prefix.to_string()
    } else {
        format!("{instance_prefix}.")
    };

    // Identify internal signals belonging to `instance_prefix.*` (including post-`async2sync` and
    // post-`clk2fflogic` renamed FF states `$async2sync_q_<inst>.*`, `$clk2ff_q_<inst>.*`, etc.).
    let async_prefix = format!("$async2sync_q_{prefix_dot}");
    let clk_q_prefix = format!("$clk2ff_q_{prefix_dot}");
    let clk_d_prefix = format!("$clk2ff_d_{prefix_dot}");
    let mut sub_sigs: HashSet<SignalId> = HashSet::new();
    for s in &m.signals {
        if s.name.starts_with(&prefix_dot)
            || s.name.starts_with(&async_prefix)
            || s.name.starts_with(&clk_q_prefix)
            || s.name.starts_with(&clk_d_prefix)
        {
            sub_sigs.insert(s.id);
        }
    }
    if sub_sigs.is_empty() {
        return 0;
    }

    // Keep parent->submodule input port bindings (`connect u_sub.in_port = <parent_expr>`);
    // remove internal FFs, mem_writes, comb_mem_writes, and internal comb assignments driven inside the submodule!
    let mut freed = HashSet::new();
    m.ffs.retain(|f| {
        if sub_sigs.contains(&f.signal) {
            freed.insert(f.signal);
            false
        } else {
            true
        }
    });
    let memories = &m.memories;
    m.mem_writes
        .retain(|w| !memories[w.mem.0].name.starts_with(&prefix_dot));
    m.comb_mem_writes
        .retain(|w| !memories[w.mem.0].name.starts_with(&prefix_dot));

    // Helper: returns true iff `expr` references NO signal inside `sub_sigs` (i.e. driven purely by parent/constants).
    let expr_only_parent = |root: ExprId, exprs: &[crate::ExprNode]| -> bool {
        let mut stack = vec![root];
        let mut visited = HashSet::new();
        let mut has_any_ref = false;
        while let Some(e) = stack.pop() {
            if !visited.insert(e) {
                continue;
            }
            match &exprs[e.0].kind {
                ExprKind::Const(_) => {}
                ExprKind::Signal(src) => {
                    has_any_ref = true;
                    if sub_sigs.contains(src) {
                        return false;
                    }
                }
                ExprKind::MemRead { mem, addr } => {
                    if memories[mem.0].name.starts_with(&prefix_dot) {
                        return false;
                    }
                    stack.push(*addr);
                }
                ExprKind::Not(a)
                | ExprKind::Neg(a)
                | ExprKind::RedAnd(a)
                | ExprKind::RedOr(a)
                | ExprKind::RedXor(a)
                | ExprKind::Slice { expr: a, .. }
                | ExprKind::Zext { expr: a, .. }
                | ExprKind::Sext { expr: a, .. } => stack.push(*a),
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
        // Keep parent expressions (`.rst_n(~rst)`, `.en(a & b)`, `.bus(x[7:0])`) and constant
        // input port ties (only when signal is an Input port, not an internal constant output).
        has_any_ref
    };

    let exprs = &m.exprs;
    let signals = &m.signals;
    m.comb.retain(|c| {
        if !sub_sigs.contains(&c.signal) {
            return true;
        }
        let is_const_input_tie = signals[c.signal.0].kind == SignalKind::Input
            && matches!(exprs[c.value.0].kind, ExprKind::Const(_));
        let is_parent_input = is_const_input_tie || expr_only_parent(c.value, exprs);
        if is_parent_input {
            true
        } else {
            freed.insert(c.signal);
            false
        }
    });

    for &sid in &freed {
        m.signal_mut(sid).kind = SignalKind::AnySeq;
        m.signal_mut(sid).init = None;
    }

    if promote_asserts_to_assumes {
        for p in &mut m.properties {
            let in_sub = p.name.starts_with(&prefix_dot)
                || p.name.contains(&format!(".{prefix_dot}"))
                || p.source
                    .as_deref()
                    .map(|s| s == instance_prefix || s.starts_with(&prefix_dot))
                    .unwrap_or(false);
            if in_sub && p.kind == PropertyKind::Assert {
                p.kind = PropertyKind::Assume;
            }
        }
    }

    freed.len()
}

/// Replace a signal's driver with a free symbolic `AnySeq` cutpoint (sound over-approximation for scaling proofs).
pub fn apply_cutpoint(m: &mut Module, signal_name: &str) -> bool {
    let Some(sid) = m.find_signal(signal_name) else {
        return false;
    };
    m.comb.retain(|c| c.signal != sid);
    m.ffs.retain(|f| f.signal != sid);
    m.signal_mut(sid).kind = SignalKind::AnySeq;
    m.signal_mut(sid).init = None;
    true
}

/// Apply multiple signal cutpoints at once, returning how many matched.
pub fn insert_cutpoints(m: &mut Module, signal_names: &[String]) -> usize {
    signal_names
        .iter()
        .filter(|name| apply_cutpoint(m, name))
        .count()
}

/// Sound 2-slot symbolic memory abstraction (JasperGold/Questa Memory Abstraction):
/// replaces each matching `Memory` array (or all memories when `mem_names` contains `"*"`)
/// with a single arbitrary fixed address `$abs_addr_<mem>` (`AnyConst`), a 1-bit valid flag,
/// a tracked data register, and an unconstrained `AnySeq` fallback for all other addresses.
/// Any safety proof on the abstracted module is guaranteed sound for the concrete memory of any depth.
pub fn abstract_memory(m: &mut Module, mem_names: &[String]) -> usize {
    if mem_names.is_empty() || m.memories.is_empty() {
        return 0;
    }
    let wildcard = mem_names.iter().any(|n| n == "*");
    let targets: Vec<_> = m
        .memories
        .iter()
        .filter(|mem| wildcard || mem_names.iter().any(|n| n == &mem.name))
        .cloned()
        .collect();

    if targets.is_empty() {
        return 0;
    }

    let mut abstracted_ids = HashSet::new();
    // Map each abstracted `MemId` -> `(addr_expr, valid_expr, data_expr, mem_name, data_width)`.
    let mut abs_info: HashMap<crate::MemId, (ExprId, ExprId, ExprId, String, u32)> = HashMap::new();
    for mem in &targets {
        abstracted_ids.insert(mem.id);
        let addr_sig = m.add_signal(
            format!("$abs_addr_{}", mem.name),
            mem.addr_width,
            false,
            SignalKind::AnyConst,
        );
        let valid_sig = m.add_signal(
            format!("$abs_valid_{}", mem.name),
            1,
            false,
            SignalKind::Reg,
        );
        m.signal_mut(valid_sig).init = Some(ConstBits::zero(1));
        let data_sig = m.add_signal(
            format!("$abs_data_{}", mem.name),
            mem.data_width,
            false,
            SignalKind::Reg,
        );
        m.signal_mut(data_sig).init = Some(ConstBits::zero(mem.data_width));

        let e_addr = m.sig_expr(addr_sig);
        let e_valid = m.sig_expr(valid_sig);
        let e_data = m.sig_expr(data_sig);
        let one = m.c_bool(true);

        // Fold all sequential and combinational MemWrites targeting `mem.id` into `$abs_valid` / `$abs_data`.
        let writes: Vec<_> = m
            .mem_writes
            .iter()
            .chain(m.comb_mem_writes.iter())
            .filter(|mw| mw.mem == mem.id)
            .cloned()
            .collect();
        let mut next_valid = e_valid;
        let mut next_data = e_data;
        let mut write_clk = None;
        for mw in &writes {
            if write_clk.is_none() {
                write_clk = mw.clock;
            }
            let addr_eq = m.eq(mw.addr, e_addr, false);
            let hit = m.logic_and(mw.enable, addr_eq);
            next_valid = m.mux(hit, one, next_valid);
            next_data = m.mux(hit, mw.data, next_data);
        }

        m.ffs.push(Ff {
            signal: valid_sig,
            next: next_valid,
            init: Some(ConstBits::zero(1)),
            clock: write_clk,
            async_reset: None,
        });
        m.ffs.push(Ff {
            signal: data_sig,
            next: next_data,
            init: Some(ConstBits::zero(mem.data_width)),
            clock: write_clk,
            async_reset: None,
        });

        abs_info.insert(
            mem.id,
            (e_addr, e_valid, e_data, mem.name.clone(), mem.data_width),
        );
    }

    // Rewrite all `ExprKind::MemRead` of abstracted memories in a bottom-up pass that:
    // 1) Gives each read port its OWN independent `AnySeq` fallback (sound over-approximation:
    //    never forces `mem[a] == mem[b]` for distinct unwritten addresses!).
    // 2) Preserves strict bottom-up topological `ExprId` ordering and valid `expr_intern` hash-consing!
    let orig_len = m.exprs.len();
    let mut remap: Vec<ExprId> = (0..orig_len).map(ExprId).collect();
    let mut read_counter = 0usize;
    for idx in 0..orig_len {
        let node = m.exprs[idx].clone();
        let new_id = match node.kind {
            ExprKind::MemRead { mem, addr } if abs_info.contains_key(&mem) => {
                let r_addr = remap[addr.0];
                let (e_addr, e_valid, e_data, ref mname, dw) = abs_info[&mem];
                let other_sig = m.add_signal(
                    format!("$abs_other_{mname}_{read_counter}"),
                    dw,
                    false,
                    SignalKind::AnySeq,
                );
                read_counter += 1;
                let e_other = m.sig_expr(other_sig);
                let addr_eq = m.eq(r_addr, e_addr, false);
                let hit = m.logic_and(addr_eq, e_valid);
                m.mux(hit, e_data, e_other)
            }
            ExprKind::Const(_) | ExprKind::Signal(_) => ExprId(idx),
            ExprKind::Not(a) => m.intern(node.width, ExprKind::Not(remap[a.0])),
            ExprKind::Neg(a) => m.intern(node.width, ExprKind::Neg(remap[a.0])),
            ExprKind::RedAnd(a) => m.intern(1, ExprKind::RedAnd(remap[a.0])),
            ExprKind::RedOr(a) => m.intern(1, ExprKind::RedOr(remap[a.0])),
            ExprKind::RedXor(a) => m.intern(1, ExprKind::RedXor(remap[a.0])),
            ExprKind::Add(a, b) => m.intern(node.width, ExprKind::Add(remap[a.0], remap[b.0])),
            ExprKind::Sub(a, b) => m.intern(node.width, ExprKind::Sub(remap[a.0], remap[b.0])),
            ExprKind::Mul(a, b) => m.intern(node.width, ExprKind::Mul(remap[a.0], remap[b.0])),
            ExprKind::UDiv(a, b) => m.intern(node.width, ExprKind::UDiv(remap[a.0], remap[b.0])),
            ExprKind::SDiv(a, b) => m.intern(node.width, ExprKind::SDiv(remap[a.0], remap[b.0])),
            ExprKind::UMod(a, b) => m.intern(node.width, ExprKind::UMod(remap[a.0], remap[b.0])),
            ExprKind::SMod(a, b) => m.intern(node.width, ExprKind::SMod(remap[a.0], remap[b.0])),
            ExprKind::And(a, b) => m.intern(node.width, ExprKind::And(remap[a.0], remap[b.0])),
            ExprKind::Or(a, b) => m.intern(node.width, ExprKind::Or(remap[a.0], remap[b.0])),
            ExprKind::Xor(a, b) => m.intern(node.width, ExprKind::Xor(remap[a.0], remap[b.0])),
            ExprKind::Shl(a, b) => m.intern(node.width, ExprKind::Shl(remap[a.0], remap[b.0])),
            ExprKind::Lshr(a, b) => m.intern(node.width, ExprKind::Lshr(remap[a.0], remap[b.0])),
            ExprKind::Ashr(a, b) => m.intern(node.width, ExprKind::Ashr(remap[a.0], remap[b.0])),
            ExprKind::Eq(a, b) => m.intern(1, ExprKind::Eq(remap[a.0], remap[b.0])),
            ExprKind::Ne(a, b) => m.intern(1, ExprKind::Ne(remap[a.0], remap[b.0])),
            ExprKind::Ult(a, b) => m.intern(1, ExprKind::Ult(remap[a.0], remap[b.0])),
            ExprKind::Ule(a, b) => m.intern(1, ExprKind::Ule(remap[a.0], remap[b.0])),
            ExprKind::Slt(a, b) => m.intern(1, ExprKind::Slt(remap[a.0], remap[b.0])),
            ExprKind::Sle(a, b) => m.intern(1, ExprKind::Sle(remap[a.0], remap[b.0])),
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => m.mux(remap[cond.0], remap[then_val.0], remap[else_val.0]),
            ExprKind::Concat(parts) => {
                let mapped: Vec<ExprId> = parts.into_iter().map(|p| remap[p.0]).collect();
                m.concat(mapped)
            }
            ExprKind::Slice { expr, hi, lo } => m.slice(remap[expr.0], hi, lo),
            ExprKind::Zext { expr, width } => m.intern(
                node.width,
                ExprKind::Zext {
                    expr: remap[expr.0],
                    width,
                },
            ),
            ExprKind::Sext { expr, width } => m.intern(
                node.width,
                ExprKind::Sext {
                    expr: remap[expr.0],
                    width,
                },
            ),
            ExprKind::MemRead { mem, addr } => m.intern(
                node.width,
                ExprKind::MemRead {
                    mem,
                    addr: remap[addr.0],
                },
            ),
        };
        remap[idx] = new_id;
    }

    let map_id = |id: ExprId| -> ExprId {
        if id.0 < remap.len() {
            remap[id.0]
        } else {
            id
        }
    };
    for c in &mut m.comb {
        c.value = map_id(c.value);
    }
    for ff in &mut m.ffs {
        ff.next = map_id(ff.next);
        if let Some(ar) = &mut ff.async_reset {
            ar.cond = map_id(ar.cond);
            ar.reset_val = map_id(ar.reset_val);
        }
    }
    for mw in &mut m.mem_writes {
        mw.addr = map_id(mw.addr);
        mw.data = map_id(mw.data);
        mw.enable = map_id(mw.enable);
    }
    for mw in &mut m.comb_mem_writes {
        mw.addr = map_id(mw.addr);
        mw.data = map_id(mw.data);
        mw.enable = map_id(mw.enable);
    }
    for p in &mut m.properties {
        p.cond = map_id(p.cond);
        p.en = map_id(p.en);
    }

    m.mem_writes.retain(|mw| !abstracted_ids.contains(&mw.mem));
    m.comb_mem_writes
        .retain(|mw| !abstracted_ids.contains(&mw.mem));
    targets.len()
}

/// Sound counter abstraction: replaces wide timer/prescaler flip-flops with unconstrained
/// symbolic next-state values so protocol proofs do not unroll long timer epochs.
pub fn abstract_counter(m: &mut Module, counter_names: &[String]) -> usize {
    let mut count = 0usize;
    for name in counter_names {
        let Some(sid) = m.find_signal(name) else {
            continue;
        };
        let w = m.signal(sid).width;
        let signed = m.signal(sid).signed;
        let free_sig = m.add_signal(format!("$abs_cnt_{name}"), w, signed, SignalKind::AnySeq);
        let free_expr = m.sig_expr(free_sig);
        let mut updated = false;
        for ff in &mut m.ffs {
            if ff.signal == sid {
                ff.next = free_expr;
                updated = true;
            }
        }
        if updated {
            count += 1;
        }
    }
    count
}


