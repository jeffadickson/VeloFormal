use crate::{ConstBits, ExprId, ExprKind, Module, SignalId};
use std::collections::HashMap;

/// Break bit-level false word cycles (e.g. ripple-carry `assign c[i+1] = f(c[i])`)
/// by substituting constant bit-slices of a combinational signal into its own definition.
pub fn resolve_self_slices(module: &mut Module) {
    // Pass 1: direct self-slice substitution within a single CombAssign.
    for idx in 0..module.comb.len() {
        let sig = module.comb[idx].signal;
        let width = module.signal(sig).width;
        let start_exprs = module.exprs.len();
        // Repeatedly extract bit-slices of `sig` from its current expression and substitute.
        for _ in 0..=width {
            let root = module.comb[idx].value;
            let mut bit_map = extract_bit_slices(module, root);
            // Only substitute `(hi, lo) -> rep` when `rep` itself does not depend on any
            // overlapping bit-range of `sig` (otherwise substitution duplicates self-refs exponentially).
            bit_map.retain(|&(hi, lo), &mut rep| {
                !expr_references_sig_range(module, rep, sig, hi, lo)
            });
            if bit_map.is_empty() {
                break;
            }
            let mut cache = HashMap::new();
            let replaced = subst_sig_slices(module, root, sig, &bit_map, &mut cache);
            if replaced == root {
                break;
            }
            module.comb[idx].value = replaced;
            if module.exprs.len().saturating_sub(start_exprs) > 32768 {
                break;
            }
        }
    }

    // Pass 2: cross-signal slice-level dependency splitting.
    // Precompute the set of signals that are sliced anywhere in `module.comb` in one O(E) scan.
    let mut sliced_sigs: std::collections::HashSet<SignalId> = std::collections::HashSet::new();
    for e in &module.exprs {
        if let ExprKind::Slice { expr, .. } = e.kind {
            if let ExprKind::Signal(s) = module.expr(expr).kind {
                sliced_sigs.insert(s);
            }
        }
    }

    let orig_len = module.comb.len();
    for idx in 0..orig_len {
        let sig = module.comb[idx].signal;
        if !sliced_sigs.contains(&sig) {
            continue;
        }
        let root = module.comb[idx].value;
        let leaves: Vec<(u32, u32, ExprId)> = match module.expr(root).kind {
            ExprKind::Concat(_) => {
                let mut out = Vec::new();
                collect_concat_leaves(module, root, 0, &mut out);
                out
            }
            ExprKind::Mux { .. } => {
                let Some(bounds) = collect_mux_concat_bounds(module, root) else {
                    continue;
                };
                if bounds.len() < 2 {
                    continue;
                }
                bounds
                    .into_iter()
                    .map(|(hi, lo)| {
                        let mut memo = HashMap::new();
                        (hi, lo, slice_through_mux(module, root, hi, lo, &mut memo))
                    })
                    .collect()
            }
            _ => continue,
        };
        if leaves.len() < 2 {
            continue;
        }
        // Double-check `sig` is still sliced in current `module.comb`.
        if !module
            .comb
            .iter()
            .any(|c| expr_has_slice_of(module, c.value, sig))
        {
            continue;
        }
        let base_name = module.signal(sig).name.clone();
        let mut slice_wire_map: HashMap<(u32, u32), ExprId> = HashMap::new();
        let mut msb_to_lsb_wires: Vec<ExprId> = Vec::with_capacity(leaves.len());
        for &(hi, lo, part_expr) in &leaves {
            let pw = hi - lo + 1;
            let wname = format!("$slice_{base_name}_{hi}_{lo}");
            let wsig = module.add_signal(wname, pw, false, crate::SignalKind::Wire);
            let wexpr = module.sig_expr(wsig);
            module.comb.push(crate::CombAssign {
                signal: wsig,
                value: part_expr,
            });
            slice_wire_map.insert((hi, lo), wexpr);
            msb_to_lsb_wires.push(wexpr);
        }
        // `collect_concat_leaves` / `collect_mux_concat_bounds` are MSB-first, matching `module.concat`.
        module.comb[idx].value = module.concat(msb_to_lsb_wires);

        let mut cache = HashMap::new();
        for j in 0..module.comb.len() {
            if j == idx {
                continue;
            }
            let cur = module.comb[j].value;
            let next = subst_sig_slices(module, cur, sig, &slice_wire_map, &mut cache);
            module.comb[j].value = next;
        }
    }
}

/// Collect common `(hi, lo)` MSB-first slice boundaries for a `Mux` tree whose leaves are
/// `Concat`s and/or `Const`s. Returns `None` if any leaf is neither `Concat` nor `Const` or
/// if non-const leaves do not share at least 2 common boundaries.
fn collect_mux_concat_bounds(module: &Module, root: ExprId) -> Option<Vec<(u32, u32)>> {
    let w = module.width(root);
    if w < 2 {
        return None;
    }
    let mut stack = vec![root];
    let mut seen: std::collections::HashSet<ExprId> = std::collections::HashSet::new();
    let mut common_splits: Option<std::collections::BTreeSet<u32>> = None;
    let mut saw_concat = false;
    while let Some(e) = stack.pop() {
        if !seen.insert(e) {
            continue;
        }
        if seen.len() > 64 {
            return None;
        }
        match &module.expr(e).kind {
            ExprKind::Mux {
                then_val,
                else_val,
                ..
            } => {
                stack.push(*then_val);
                stack.push(*else_val);
            }
            ExprKind::Const(_) => {}
            ExprKind::Concat(_) => {
                saw_concat = true;
                let mut leaves = Vec::new();
                collect_concat_leaves(module, e, 0, &mut leaves);
                // Split points are the low bit positions (excluding 0) between adjacent leaves.
                let splits: std::collections::BTreeSet<u32> = leaves
                    .iter()
                    .map(|&(_, lo, _)| lo)
                    .filter(|&lo| lo > 0 && lo < w)
                    .collect();
                common_splits = Some(match common_splits {
                    None => splits,
                    Some(prev) => prev.intersection(&splits).copied().collect(),
                });
            }
            _ => return None,
        }
    }
    if !saw_concat {
        return None;
    }
    let splits = common_splits?;
    if splits.is_empty() {
        return None;
    }
    // Convert sorted split points into MSB-first `(hi, lo)` ranges.
    let mut pts: Vec<u32> = Vec::with_capacity(splits.len() + 2);
    pts.push(0);
    pts.extend(splits);
    pts.push(w);
    let mut bounds: Vec<(u32, u32)> = pts
        .windows(2)
        .map(|win| (win[1] - 1, win[0]))
        .collect();
    bounds.reverse();
    Some(bounds)
}

/// Push `Slice(hi, lo)` through a `Mux` tree with DAG memoization so shared muxes stay O(N).
fn slice_through_mux(
    module: &mut Module,
    expr: ExprId,
    hi: u32,
    lo: u32,
    memo: &mut HashMap<ExprId, ExprId>,
) -> ExprId {
    if let Some(&res) = memo.get(&expr) {
        return res;
    }
    let res = if let ExprKind::Mux {
        cond,
        then_val,
        else_val,
    } = module.expr(expr).kind
    {
        let t = slice_through_mux(module, then_val, hi, lo, memo);
        let e = slice_through_mux(module, else_val, hi, lo, memo);
        module.mux(cond, t, e)
    } else {
        module.slice(expr, hi, lo)
    };
    memo.insert(expr, res);
    res
}

fn collect_concat_leaves(
    module: &Module,
    expr: ExprId,
    lsb_offset: u32,
    out: &mut Vec<(u32, u32, ExprId)>,
) {
    let mut stack = vec![(expr, lsb_offset)];
    while let Some((cur, off)) = stack.pop() {
        let w = module.width(cur);
        if let ExprKind::Concat(parts) = &module.expr(cur).kind {
            let mut cur_hi = off + w;
            let mut children = Vec::with_capacity(parts.len());
            for &p in parts {
                let pw = module.width(p);
                cur_hi -= pw;
                children.push((p, cur_hi));
            }
            for ch in children.into_iter().rev() {
                stack.push(ch);
            }
        } else {
            out.push((off + w - 1, off, cur));
        }
    }
}

fn expr_references_sig_range(
    module: &Module,
    root: ExprId,
    target: SignalId,
    hi: u32,
    lo: u32,
) -> bool {
    let mut visited = std::collections::HashSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        match &module.expr(id).kind {
            ExprKind::Signal(s) if *s == target => return true,
            ExprKind::Slice {
                expr: inner,
                hi: s_hi,
                lo: s_lo,
            } if matches!(module.expr(*inner).kind, ExprKind::Signal(s) if s == target) => {
                if *s_hi >= lo && *s_lo <= hi {
                    return true;
                }
            }
            other => {
                for_each_child(other, |c| stack.push(c));
            }
        }
    }
    false
}

fn expr_has_slice_of(module: &Module, root: ExprId, target: SignalId) -> bool {
    let mut visited = std::collections::HashSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        match &module.expr(id).kind {
            ExprKind::Slice { expr, .. } => {
                if matches!(module.expr(*expr).kind, ExprKind::Signal(s) if s == target) {
                    return true;
                }
                stack.push(*expr);
            }
            other => {
                for_each_child(other, |c| stack.push(c));
            }
        }
    }
    false
}

fn for_each_child(kind: &ExprKind, mut f: impl FnMut(ExprId)) {
    match kind {
        ExprKind::Const(_) | ExprKind::Signal(_) => {}
        ExprKind::Not(a)
        | ExprKind::Neg(a)
        | ExprKind::RedAnd(a)
        | ExprKind::RedOr(a)
        | ExprKind::RedXor(a)
        | ExprKind::Slice { expr: a, .. }
        | ExprKind::Zext { expr: a, .. }
        | ExprKind::Sext { expr: a, .. }
        | ExprKind::MemRead { addr: a, .. } => f(*a),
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
            f(*a);
            f(*b);
        }
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            f(*cond);
            f(*then_val);
            f(*else_val);
        }
        ExprKind::Concat(parts) => {
            for &p in parts {
                f(p);
            }
        }
    }
}

fn extract_bit_slices(module: &Module, expr: ExprId) -> HashMap<(u32, u32), ExprId> {
    let mut map = HashMap::new();
    collect_slices(module, expr, 0, &mut map);
    map
}

fn collect_slices(
    module: &Module,
    expr: ExprId,
    lsb_offset: u32,
    map: &mut HashMap<(u32, u32), ExprId>,
) {
    let mut stack = vec![(expr, lsb_offset)];
    while let Some((cur, off)) = stack.pop() {
        let w = module.width(cur);
        map.insert((off + w - 1, off), cur);
        if let ExprKind::Concat(parts) = &module.expr(cur).kind {
            let mut cur_hi = off + w;
            for &p in parts {
                let pw = module.width(p);
                cur_hi -= pw;
                stack.push((p, cur_hi));
            }
        }
    }
}

fn subst_sig_slices(
    module: &mut Module,
    expr: ExprId,
    target: SignalId,
    slices: &HashMap<(u32, u32), ExprId>,
    cache: &mut HashMap<ExprId, ExprId>,
) -> ExprId {
    if let Some(&r) = cache.get(&expr) {
        return r;
    }
    let node = module.expr(expr).clone();
    let res = match node.kind {
        ExprKind::Slice { expr: inner, hi, lo } => {
            if matches!(module.expr(inner).kind, ExprKind::Signal(s) if s == target) {
                if let Some(&rep) = slices.get(&(hi, lo)) {
                    // Only substitute if `rep` does not directly refer back to the exact same slice.
                    if rep != expr {
                        cache.insert(expr, rep);
                        return rep;
                    }
                }
                // Also support sub-slice containment: if `(hi, lo)` lies strictly inside a mapped
                // slice `(s_hi, s_lo) -> rep`, forward to `slice(rep, hi - s_lo, lo - s_lo)`.
                if let Some((&(_s_hi, s_lo), &rep)) = slices
                    .iter()
                    .find(|(&(s_hi, s_lo), _)| s_lo <= lo && hi <= s_hi && (s_hi != hi || s_lo != lo))
                {
                    let sub = module.slice(rep, hi - s_lo, lo - s_lo);
                    if sub != expr {
                        cache.insert(expr, sub);
                        return sub;
                    }
                }
                // Also support multi-leaf covering: if `(hi, lo)` spans multiple finer-grained
                // disjoint leaves (e.g. 64-bit round read spanning 1-bit or 4-bit S-box leaves),
                // assemble `Concat` of the overlapping leaf slices MSB-to-LSB.
                let mut overlapping: Vec<(u32, u32, ExprId)> = slices
                    .iter()
                    .filter(|(&(s_hi, s_lo), _)| s_hi >= lo && s_lo <= hi && (s_hi != hi || s_lo != lo))
                    .map(|(&(s_hi, s_lo), &rep)| (s_hi, s_lo, rep))
                    .collect();
                if overlapping.len() >= 2 {
                    // Sort MSB-first (descending s_hi).
                    overlapping.sort_by(|a, b| b.0.cmp(&a.0));
                    let mut cur = hi + 1;
                    let mut parts = Vec::with_capacity(overlapping.len());
                    let mut covered = true;
                    for (s_hi, s_lo, rep) in overlapping {
                        let seg_hi = s_hi.min(hi);
                        let seg_lo = s_lo.max(lo);
                        if seg_hi + 1 != cur {
                            covered = false;
                            break;
                        }
                        let sub = if seg_hi == s_hi && seg_lo == s_lo {
                            rep
                        } else {
                            module.slice(rep, seg_hi - s_lo, seg_lo - s_lo)
                        };
                        parts.push(sub);
                        cur = seg_lo;
                    }
                    if covered && cur == lo && !parts.is_empty() {
                        let assembled = module.concat(parts);
                        if assembled != expr {
                            cache.insert(expr, assembled);
                            return assembled;
                        }
                    }
                }
            }
            let ni = subst_sig_slices(module, inner, target, slices, cache);
            module.slice(ni, hi, lo)
        }
        ExprKind::Const(_) | ExprKind::Signal(_) => expr,
        ExprKind::Not(a) => {
            let a = subst_sig_slices(module, a, target, slices, cache);
            module.intern(node.width, ExprKind::Not(a))
        }
        ExprKind::Neg(a) => {
            let a = subst_sig_slices(module, a, target, slices, cache);
            module.intern(node.width, ExprKind::Neg(a))
        }
        ExprKind::RedAnd(a) => {
            let a = subst_sig_slices(module, a, target, slices, cache);
            module.intern(1, ExprKind::RedAnd(a))
        }
        ExprKind::RedOr(a) => {
            let a = subst_sig_slices(module, a, target, slices, cache);
            module.intern(1, ExprKind::RedOr(a))
        }
        ExprKind::RedXor(a) => {
            let a = subst_sig_slices(module, a, target, slices, cache);
            module.intern(1, ExprKind::RedXor(a))
        }
        ExprKind::Add(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::Add),
        ExprKind::Sub(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::Sub),
        ExprKind::Mul(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::Mul),
        ExprKind::UDiv(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::UDiv),
        ExprKind::SDiv(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::SDiv),
        ExprKind::UMod(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::UMod),
        ExprKind::SMod(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::SMod),
        ExprKind::And(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::And),
        ExprKind::Or(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::Or),
        ExprKind::Xor(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::Xor),
        ExprKind::Shl(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::Shl),
        ExprKind::Lshr(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::Lshr),
        ExprKind::Ashr(a, b) => subst_bin(module, node.width, a, b, target, slices, cache, ExprKind::Ashr),
        ExprKind::Eq(a, b) => subst_bin(module, 1, a, b, target, slices, cache, ExprKind::Eq),
        ExprKind::Ne(a, b) => subst_bin(module, 1, a, b, target, slices, cache, ExprKind::Ne),
        ExprKind::Ult(a, b) => subst_bin(module, 1, a, b, target, slices, cache, ExprKind::Ult),
        ExprKind::Ule(a, b) => subst_bin(module, 1, a, b, target, slices, cache, ExprKind::Ule),
        ExprKind::Slt(a, b) => subst_bin(module, 1, a, b, target, slices, cache, ExprKind::Slt),
        ExprKind::Sle(a, b) => subst_bin(module, 1, a, b, target, slices, cache, ExprKind::Sle),
        ExprKind::Mux { cond, then_val, else_val } => {
            let c = subst_sig_slices(module, cond, target, slices, cache);
            let t = subst_sig_slices(module, then_val, target, slices, cache);
            let e = subst_sig_slices(module, else_val, target, slices, cache);
            module.mux(c, t, e)
        }
        ExprKind::Concat(parts) => {
            let np: Vec<ExprId> = parts
                .into_iter()
                .map(|p| subst_sig_slices(module, p, target, slices, cache))
                .collect();
            module.concat(np)
        }
        ExprKind::Zext { expr: a, width } => {
            let a = subst_sig_slices(module, a, target, slices, cache);
            module.resize(a, width, false)
        }
        ExprKind::Sext { expr: a, width } => {
            let a = subst_sig_slices(module, a, target, slices, cache);
            module.resize(a, width, true)
        }
        ExprKind::MemRead { mem, addr } => {
            let a = subst_sig_slices(module, addr, target, slices, cache);
            module.intern(node.width, ExprKind::MemRead { mem, addr: a })
        }
    };
    cache.insert(expr, res);
    res
}

fn subst_bin(
    module: &mut Module,
    width: u32,
    a: ExprId,
    b: ExprId,
    target: SignalId,
    slices: &HashMap<(u32, u32), ExprId>,
    cache: &mut HashMap<ExprId, ExprId>,
    ctor: fn(ExprId, ExprId) -> ExprKind,
) -> ExprId {
    let a = subst_sig_slices(module, a, target, slices, cache);
    let b = subst_sig_slices(module, b, target, slices, cache);
    module.intern(width, ctor(a, b))
}

/// Word-level constant folding and algebraic simplification pass (analogous to Yosys `opt_expr`).
pub fn optimize(module: &mut Module) {
    // Fold constant muxes, trivial double-negations, and constant unary/binary ops
    // by rebuilding expressions bottom-up.
    let len = module.exprs.len();
    let mut remap: Vec<ExprId> = (0..len).map(ExprId).collect();

    for i in 0..len {
        let node = module.exprs[i].clone();
        let folded = fold_node(module, node.width, &node.kind, &remap);
        remap[i] = folded;
    }

    for c in &mut module.comb {
        c.value = remap[c.value.0];
    }
    for ff in &mut module.ffs {
        ff.next = remap[ff.next.0];
        if let Some(ar) = &mut ff.async_reset {
            ar.cond = remap[ar.cond.0];
            ar.reset_val = remap[ar.reset_val.0];
        }
    }
    for mw in &mut module.mem_writes {
        mw.addr = remap[mw.addr.0];
        mw.data = remap[mw.data.0];
        mw.enable = remap[mw.enable.0];
    }
    for mw in &mut module.comb_mem_writes {
        mw.addr = remap[mw.addr.0];
        mw.data = remap[mw.data.0];
        mw.enable = remap[mw.enable.0];
    }
    for p in &mut module.properties {
        p.cond = remap[p.cond.0];
        p.en = remap[p.en.0];
    }
}

fn as_const(module: &Module, id: ExprId) -> Option<&ConstBits> {
    match &module.expr(id).kind {
        ExprKind::Const(c) => Some(c),
        _ => None,
    }
}

fn fold_node(module: &mut Module, width: u32, kind: &ExprKind, remap: &[ExprId]) -> ExprId {
    match kind {
        ExprKind::Const(c) => module.c_bits(c.clone()),
        ExprKind::Signal(s) => module.sig_expr(*s),
        ExprKind::Not(a) => {
            let a = remap[a.0];
            if let Some(c) = as_const(module, a).cloned() {
                let inv: String = c
                    .bits
                    .chars()
                    .map(|ch| if ch == '0' { '1' } else { '0' })
                    .collect();
                return module.c_bits(ConstBits::new(c.width, inv));
            }
            if let ExprKind::Not(inner) = module.expr(a).kind {
                return inner;
            }
            module.intern(width, ExprKind::Not(a))
        }
        ExprKind::Neg(a) => {
            let a = remap[a.0];
            if let Some(v) = as_const(module, a).and_then(|c| c.to_u128()) {
                let mask = if width == 128 {
                    u128::MAX
                } else {
                    (1u128 << width) - 1
                };
                return module.c_bits(ConstBits::from_u128(width, v.wrapping_neg() & mask));
            }
            module.intern(width, ExprKind::Neg(a))
        }
        ExprKind::RedAnd(a) => {
            let a = remap[a.0];
            if module.width(a) == 1 {
                return a;
            }
            if let Some(c) = as_const(module, a) {
                return module.c_bool(c.is_all_ones());
            }
            module.intern(1, ExprKind::RedAnd(a))
        }
        ExprKind::RedOr(a) => {
            let a = remap[a.0];
            if module.width(a) == 1 {
                return a;
            }
            if let Some(c) = as_const(module, a) {
                return module.c_bool(!c.is_zero());
            }
            module.intern(1, ExprKind::RedOr(a))
        }
        ExprKind::RedXor(a) => {
            let a = remap[a.0];
            if module.width(a) == 1 {
                return a;
            }
            if let Some(c) = as_const(module, a) {
                let ones = c.bits.bytes().filter(|&b| b == b'1').count();
                return module.c_bool(ones % 2 == 1);
            }
            module.intern(1, ExprKind::RedXor(a))
        }
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            let mut cond = remap[cond.0];
            let mut then_val = remap[then_val.0];
            let mut else_val = remap[else_val.0];
            // Canonicalize `Mux(Not(c), t, e) -> Mux(c, e, t)`.
            if let ExprKind::Not(inner_c) = module.expr(cond).kind {
                cond = inner_c;
                std::mem::swap(&mut then_val, &mut else_val);
            }
            // Simplify 1-bit muxes with constant arms into direct boolean ops.
            if width == 1 {
                if let Some(ct) = as_const(module, then_val) {
                    if ct.is_all_ones() {
                        return module.intern(1, ExprKind::Or(cond, else_val));
                    }
                    if ct.is_zero() {
                        let nc = module.not(cond);
                        return module.intern(1, ExprKind::And(nc, else_val));
                    }
                }
                if let Some(ce) = as_const(module, else_val) {
                    if ce.is_zero() {
                        return module.intern(1, ExprKind::And(cond, then_val));
                    }
                    if ce.is_all_ones() {
                        let nc = module.not(cond);
                        return module.intern(1, ExprKind::Or(nc, then_val));
                    }
                }
            }
            module.mux(cond, then_val, else_val)
        }
        ExprKind::And(a, b) => {
            let mut a = remap[a.0];
            let mut b = remap[b.0];
            if a == b {
                return a;
            }
            if matches!(module.expr(a).kind, ExprKind::Not(x) if x == b)
                || matches!(module.expr(b).kind, ExprKind::Not(x) if x == a)
            {
                return module.c_bits(ConstBits::zero(width));
            }
            if let (Some(ca), Some(cb)) = (as_const(module, a).cloned(), as_const(module, b).cloned())
            {
                let bits: String = ca
                    .bits
                    .bytes()
                    .zip(cb.bits.bytes())
                    .map(|(x, y)| if x == b'1' && y == b'1' { '1' } else { '0' })
                    .collect();
                return module.c_bits(ConstBits::new(width, bits));
            }
            if let Some(c) = as_const(module, a) {
                if c.is_zero() {
                    return module.c_bits(ConstBits::zero(width));
                }
                if c.is_all_ones() {
                    return b;
                }
            }
            if let Some(c) = as_const(module, b) {
                if c.is_zero() {
                    return module.c_bits(ConstBits::zero(width));
                }
                if c.is_all_ones() {
                    return a;
                }
            }
            if a.0 > b.0 {
                std::mem::swap(&mut a, &mut b);
            }
            module.intern(width, ExprKind::And(a, b))
        }
        ExprKind::Or(a, b) => {
            let mut a = remap[a.0];
            let mut b = remap[b.0];
            if a == b {
                return a;
            }
            if matches!(module.expr(a).kind, ExprKind::Not(x) if x == b)
                || matches!(module.expr(b).kind, ExprKind::Not(x) if x == a)
            {
                return module.c_bits(ConstBits::new(width, "1".repeat(width as usize)));
            }
            if let (Some(ca), Some(cb)) = (as_const(module, a).cloned(), as_const(module, b).cloned())
            {
                let bits: String = ca
                    .bits
                    .bytes()
                    .zip(cb.bits.bytes())
                    .map(|(x, y)| if x == b'1' || y == b'1' { '1' } else { '0' })
                    .collect();
                return module.c_bits(ConstBits::new(width, bits));
            }
            if let Some(c) = as_const(module, a) {
                if c.is_zero() {
                    return b;
                }
                if c.is_all_ones() {
                    return module.c_bits(ConstBits::new(width, "1".repeat(width as usize)));
                }
            }
            if let Some(c) = as_const(module, b) {
                if c.is_zero() {
                    return a;
                }
                if c.is_all_ones() {
                    return module.c_bits(ConstBits::new(width, "1".repeat(width as usize)));
                }
            }
            if a.0 > b.0 {
                std::mem::swap(&mut a, &mut b);
            }
            module.intern(width, ExprKind::Or(a, b))
        }
        ExprKind::Xor(a, b) => {
            let mut a = remap[a.0];
            let mut b = remap[b.0];
            if a == b {
                return module.c_bits(ConstBits::zero(width));
            }
            if let (Some(ca), Some(cb)) = (as_const(module, a).cloned(), as_const(module, b).cloned())
            {
                let bits: String = ca
                    .bits
                    .bytes()
                    .zip(cb.bits.bytes())
                    .map(|(x, y)| if x != y { '1' } else { '0' })
                    .collect();
                return module.c_bits(ConstBits::new(width, bits));
            }
            if let Some(c) = as_const(module, a) {
                if c.is_zero() {
                    return b;
                }
                if c.is_all_ones() {
                    return module.not(b);
                }
            }
            if let Some(c) = as_const(module, b) {
                if c.is_zero() {
                    return a;
                }
                if c.is_all_ones() {
                    return module.not(a);
                }
            }
            if a.0 > b.0 {
                std::mem::swap(&mut a, &mut b);
            }
            module.intern(width, ExprKind::Xor(a, b))
        }
        ExprKind::Add(a, b) => {
            let mut a = remap[a.0];
            let mut b = remap[b.0];
            if let Some(c) = as_const(module, a) {
                if c.is_zero() {
                    return b;
                }
            }
            if let Some(c) = as_const(module, b) {
                if c.is_zero() {
                    return a;
                }
            }
            if let (Some(va), Some(vb)) = (
                as_const(module, a).and_then(|c| c.to_u128()),
                as_const(module, b).and_then(|c| c.to_u128()),
            ) {
                let mask = if width == 128 {
                    u128::MAX
                } else {
                    (1u128 << width) - 1
                };
                return module.c_bits(ConstBits::from_u128(width, va.wrapping_add(vb) & mask));
            }
            if a.0 > b.0 {
                std::mem::swap(&mut a, &mut b);
            }
            module.intern(width, ExprKind::Add(a, b))
        }
        ExprKind::Sub(a, b) => {
            let a = remap[a.0];
            let b = remap[b.0];
            if a == b {
                return module.c_bits(ConstBits::zero(width));
            }
            if let Some(c) = as_const(module, b) {
                if c.is_zero() {
                    return a;
                }
            }
            if let (Some(va), Some(vb)) = (
                as_const(module, a).and_then(|c| c.to_u128()),
                as_const(module, b).and_then(|c| c.to_u128()),
            ) {
                let mask = if width == 128 {
                    u128::MAX
                } else {
                    (1u128 << width) - 1
                };
                return module.c_bits(ConstBits::from_u128(width, va.wrapping_sub(vb) & mask));
            }
            module.intern(width, ExprKind::Sub(a, b))
        }
        ExprKind::Mul(a, b) => {
            let mut a = remap[a.0];
            let mut b = remap[b.0];
            if let (Some(va), Some(vb)) = (
                as_const(module, a).and_then(|c| c.to_u128()),
                as_const(module, b).and_then(|c| c.to_u128()),
            ) {
                let mask = if width == 128 {
                    u128::MAX
                } else {
                    (1u128 << width) - 1
                };
                return module.c_bits(ConstBits::from_u128(width, va.wrapping_mul(vb) & mask));
            }
            if let Some(c) = as_const(module, a) {
                if c.is_zero() {
                    return module.c_bits(ConstBits::zero(width));
                }
                if let Some(v) = c.to_u128() {
                    if v == 1 {
                        return b;
                    }
                    if v.is_power_of_two() && width <= 128 {
                        let sh = module.c_u64(width, v.trailing_zeros() as u64);
                        return module.intern(width, ExprKind::Shl(b, sh));
                    }
                }
            }
            if let Some(c) = as_const(module, b) {
                if c.is_zero() {
                    return module.c_bits(ConstBits::zero(width));
                }
                if let Some(v) = c.to_u128() {
                    if v == 1 {
                        return a;
                    }
                    if v.is_power_of_two() && width <= 128 {
                        let sh = module.c_u64(width, v.trailing_zeros() as u64);
                        return module.intern(width, ExprKind::Shl(a, sh));
                    }
                }
            }
            if a.0 > b.0 {
                std::mem::swap(&mut a, &mut b);
            }
            module.intern(width, ExprKind::Mul(a, b))
        }
        ExprKind::UDiv(a, b) => {
            let a = remap[a.0];
            let b = remap[b.0];
            if let (Some(va), Some(vb)) = (
                as_const(module, a).and_then(|c| c.to_u128()),
                as_const(module, b).and_then(|c| c.to_u128()),
            ) {
                if vb != 0 {
                    return module.c_bits(ConstBits::from_u128(width, va / vb));
                }
            }
            if as_const(module, b).and_then(|c| c.to_u128()) == Some(1) {
                return a;
            }
            module.intern(width, ExprKind::UDiv(a, b))
        }
        ExprKind::SDiv(a, b) => module.intern(width, ExprKind::SDiv(remap[a.0], remap[b.0])),
        ExprKind::UMod(a, b) => {
            let a = remap[a.0];
            let b = remap[b.0];
            if let (Some(va), Some(vb)) = (
                as_const(module, a).and_then(|c| c.to_u128()),
                as_const(module, b).and_then(|c| c.to_u128()),
            ) {
                if vb != 0 {
                    return module.c_bits(ConstBits::from_u128(width, va % vb));
                }
            }
            module.intern(width, ExprKind::UMod(a, b))
        }
        ExprKind::SMod(a, b) => module.intern(width, ExprKind::SMod(remap[a.0], remap[b.0])),
        ExprKind::Shl(a, b) => {
            let a = remap[a.0];
            let b = remap[b.0];
            if let Some(sb) = as_const(module, b).and_then(|c| c.to_u128()) {
                if sb == 0 {
                    return a;
                }
                if sb >= width as u128 {
                    return module.c_bits(ConstBits::zero(width));
                }
                if let Some(va) = as_const(module, a).and_then(|c| c.to_u128()) {
                    let mask = if width == 128 { u128::MAX } else { (1u128 << width) - 1 };
                    return module.c_bits(ConstBits::from_u128(width, (va << (sb as u32)) & mask));
                }
            }
            module.intern(width, ExprKind::Shl(a, b))
        }
        ExprKind::Lshr(a, b) => {
            let a = remap[a.0];
            let b = remap[b.0];
            if let Some(sb) = as_const(module, b).and_then(|c| c.to_u128()) {
                if sb == 0 {
                    return a;
                }
                if sb >= width as u128 {
                    return module.c_bits(ConstBits::zero(width));
                }
                if let Some(va) = as_const(module, a).and_then(|c| c.to_u128()) {
                    return module.c_bits(ConstBits::from_u128(width, va >> (sb as u32)));
                }
            }
            module.intern(width, ExprKind::Lshr(a, b))
        }
        ExprKind::Ashr(a, b) => {
            let a = remap[a.0];
            let b = remap[b.0];
            if let Some(sb) = as_const(module, b).and_then(|c| c.to_u128()) {
                if sb == 0 {
                    return a;
                }
            }
            module.intern(width, ExprKind::Ashr(a, b))
        }
        ExprKind::Eq(a, b) => {
            let mut a = remap[a.0];
            let mut b = remap[b.0];
            if a == b {
                return module.c_bool(true);
            }
            if let (Some(ca), Some(cb)) = (as_const(module, a), as_const(module, b)) {
                return module.c_bool(ca == cb);
            }
            if module.width(a) == 1 {
                if let Some(ca) = as_const(module, a) {
                    return if ca.is_zero() { module.not(b) } else { b };
                }
                if let Some(cb) = as_const(module, b) {
                    return if cb.is_zero() { module.not(a) } else { a };
                }
            }
            if a.0 > b.0 {
                std::mem::swap(&mut a, &mut b);
            }
            module.intern(1, ExprKind::Eq(a, b))
        }
        ExprKind::Ne(a, b) => {
            let mut a = remap[a.0];
            let mut b = remap[b.0];
            if a == b {
                return module.c_bool(false);
            }
            if let (Some(ca), Some(cb)) = (as_const(module, a), as_const(module, b)) {
                return module.c_bool(ca != cb);
            }
            if module.width(a) == 1 {
                if let Some(ca) = as_const(module, a) {
                    return if ca.is_zero() { b } else { module.not(b) };
                }
                if let Some(cb) = as_const(module, b) {
                    return if cb.is_zero() { a } else { module.not(a) };
                }
            }
            if a.0 > b.0 {
                std::mem::swap(&mut a, &mut b);
            }
            module.intern(1, ExprKind::Ne(a, b))
        }
        ExprKind::Ult(a, b) => {
            let a = remap[a.0];
            let b = remap[b.0];
            if a == b {
                return module.c_bool(false);
            }
            if let (Some(va), Some(vb)) = (
                as_const(module, a).and_then(|c| c.to_u128()),
                as_const(module, b).and_then(|c| c.to_u128()),
            ) {
                return module.c_bool(va < vb);
            }
            module.intern(1, ExprKind::Ult(a, b))
        }
        ExprKind::Ule(a, b) => {
            let a = remap[a.0];
            let b = remap[b.0];
            if a == b {
                return module.c_bool(true);
            }
            if let (Some(va), Some(vb)) = (
                as_const(module, a).and_then(|c| c.to_u128()),
                as_const(module, b).and_then(|c| c.to_u128()),
            ) {
                return module.c_bool(va <= vb);
            }
            module.intern(1, ExprKind::Ule(a, b))
        }
        ExprKind::Slt(a, b) => {
            let a = remap[a.0];
            let b = remap[b.0];
            if a == b {
                return module.c_bool(false);
            }
            module.intern(1, ExprKind::Slt(a, b))
        }
        ExprKind::Sle(a, b) => {
            let a = remap[a.0];
            let b = remap[b.0];
            if a == b {
                return module.c_bool(true);
            }
            module.intern(1, ExprKind::Sle(a, b))
        }
        ExprKind::Concat(parts) => {
            let mapped: Vec<ExprId> = parts.iter().map(|p| remap[p.0]).collect();
            if mapped.iter().all(|&p| as_const(module, p).is_some()) {
                let mut bits = String::new();
                for &p in &mapped {
                    bits.push_str(&as_const(module, p).unwrap().bits);
                }
                return module.c_bits(ConstBits::new(width, bits));
            }
            module.concat(mapped)
        }
        ExprKind::Slice { expr, hi, lo } => {
            let e = remap[expr.0];
            if let Some(c) = as_const(module, e).cloned() {
                let start = (c.width - 1 - hi) as usize;
                let end = (c.width - lo) as usize;
                return module.c_bits(ConstBits::new(hi - lo + 1, &c.bits[start..end]));
            }
            module.slice(e, *hi, *lo)
        }
        ExprKind::Zext { expr, width: w } => {
            let e = remap[expr.0];
            if let Some(c) = as_const(module, e).cloned() {
                return module.c_bits(c.resize_zext(*w));
            }
            module.resize(e, *w, false)
        }
        ExprKind::Sext { expr, width: w } => {
            let e = remap[expr.0];
            if let Some(c) = as_const(module, e).cloned() {
                return module.c_bits(c.resize_sext(*w));
            }
            module.resize(e, *w, true)
        }
        ExprKind::MemRead { mem, addr } => {
            let addr = remap[addr.0];
            module.intern(width, ExprKind::MemRead { mem: *mem, addr })
        }
    }
}

/// Statistics returned by [`sweep_sequential`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepStats {
    pub const_ffs_removed: usize,
    pub dup_ffs_merged: usize,
    pub iterations: usize,
}

/// Sound sequential constant propagation and duplicate flip-flop merging pass
/// (analogous to Yosys `opt_dff` + `opt_merge` on initialized synchronous FFs).
///
/// - Any synchronous FF with deterministic `init == Some(C)` whose next-state
///   function preserves `C` (e.g., `next == C`, `next == Q`, or a mux tree whose
///   leaves are all `C` or `Q`) is replaced by a combinational constant `C`.
/// - Any two synchronous FFs with identical `(width, signed, init: Some(C), next, clock)`
///   are merged to a single canonical FF, with the duplicate kept as a combinational
///   alias so output ports and counterexample traces preserve every signal name.
///
/// Uninitialized FFs (`init == None`) and asynchronous-reset FFs are left untouched
/// so X-Check, fault injection, and uninitialized-state semantics remain exact.
pub fn sweep_sequential(module: &mut Module) -> SweepStats {
    let mut stats = SweepStats::default();

    for _ in 0..8 {
        stats.iterations += 1;
        optimize(module);
        propagate_comb_constants(module);
        optimize(module);

        let mut changed = false;
        let comb_targets: std::collections::HashSet<SignalId> =
            module.comb.iter().map(|c| c.signal).collect();

        // 1. Fold constant-preserving synchronous FFs.
        let mut kept_ffs = Vec::with_capacity(module.ffs.len());
        let mut sig_subst: HashMap<SignalId, ExprId> = HashMap::new();
        let old_ffs = std::mem::take(&mut module.ffs);

        for ff in old_ffs {
            let sig = module.signal(ff.signal);
            let is_free = matches!(
                sig.kind,
                crate::SignalKind::Input | crate::SignalKind::AnySeq | crate::SignalKind::AnyConst
            );
            if !is_free
                && ff.async_reset.is_none()
                && !comb_targets.contains(&ff.signal)
                && ff.init.is_some()
            {
                let init_c = ff.init.as_ref().unwrap().clone();
                if is_const_preserving(module, ff.next, ff.signal, &init_c, 0) {
                    let c_expr = module.c_bits(init_c);
                    module.comb.push(crate::CombAssign {
                        signal: ff.signal,
                        value: c_expr,
                    });
                    sig_subst.insert(ff.signal, c_expr);
                    stats.const_ffs_removed += 1;
                    changed = true;
                    continue;
                }
            }
            kept_ffs.push(ff);
        }
        module.ffs = kept_ffs;

        if !sig_subst.is_empty() {
            apply_signal_subst(module, &sig_subst);
            optimize(module);
        }

        // 2. Merge structurally identical synchronous FFs with deterministic initial state.
        let comb_targets2: std::collections::HashSet<SignalId> =
            module.comb.iter().map(|c| c.signal).collect();
        let mut seen: HashMap<
            (u32, bool, ConstBits, ExprId, Option<crate::ClockSpec>),
            SignalId,
        > = HashMap::new();
        let mut merged_ffs = Vec::with_capacity(module.ffs.len());
        let mut dup_subst: HashMap<SignalId, ExprId> = HashMap::new();
        let cur_ffs = std::mem::take(&mut module.ffs);

        for ff in cur_ffs {
            let sig = module.signal(ff.signal);
            let is_free = matches!(
                sig.kind,
                crate::SignalKind::Input | crate::SignalKind::AnySeq | crate::SignalKind::AnyConst
            );
            if !is_free
                && ff.async_reset.is_none()
                && !comb_targets2.contains(&ff.signal)
                && ff.init.is_some()
            {
                let key = (
                    sig.width,
                    sig.signed,
                    ff.init.as_ref().unwrap().clone(),
                    ff.next,
                    ff.clock,
                );
                if let Some(&canon) = seen.get(&key) {
                    let canon_e = module.sig_expr(canon);
                    module.comb.push(crate::CombAssign {
                        signal: ff.signal,
                        value: canon_e,
                    });
                    dup_subst.insert(ff.signal, canon_e);
                    stats.dup_ffs_merged += 1;
                    changed = true;
                    continue;
                }
                seen.insert(key, ff.signal);
            }
            merged_ffs.push(ff);
        }
        module.ffs = merged_ffs;

        if !dup_subst.is_empty() {
            apply_signal_subst(module, &dup_subst);
            optimize(module);
        }

        if !changed {
            break;
        }
    }

    let _ = module.topo_sort_comb();
    stats
}

fn is_const_preserving(
    module: &Module,
    expr: ExprId,
    sig: SignalId,
    init_c: &ConstBits,
    depth: usize,
) -> bool {
    if depth > 32 {
        return false;
    }
    match &module.expr(expr).kind {
        ExprKind::Const(c) => c == init_c,
        ExprKind::Signal(s) => *s == sig,
        ExprKind::Mux {
            then_val, else_val, ..
        } => {
            is_const_preserving(module, *then_val, sig, init_c, depth + 1)
                && is_const_preserving(module, *else_val, sig, init_c, depth + 1)
        }
        _ => false,
    }
}

fn propagate_comb_constants(module: &mut Module) {
    let ff_sigs: std::collections::HashSet<SignalId> =
        module.ffs.iter().map(|f| f.signal).collect();
    let mut comb_counts: HashMap<SignalId, usize> = HashMap::new();
    for c in &module.comb {
        *comb_counts.entry(c.signal).or_default() += 1;
    }
    let mut subst: HashMap<SignalId, ExprId> = HashMap::new();
    for c in &module.comb {
        if comb_counts.get(&c.signal).copied().unwrap_or(0) != 1 || ff_sigs.contains(&c.signal) {
            continue;
        }
        let kind = module.signal(c.signal).kind;
        if matches!(
            kind,
            crate::SignalKind::Input | crate::SignalKind::AnySeq | crate::SignalKind::AnyConst
        ) {
            continue;
        }
        if matches!(module.expr(c.value).kind, ExprKind::Const(_)) {
            subst.insert(c.signal, c.value);
        }
    }
    if !subst.is_empty() {
        apply_signal_subst(module, &subst);
    }
}

fn apply_signal_subst(module: &mut Module, subst: &HashMap<SignalId, ExprId>) {
    let len = module.exprs.len();
    let mut remap: Vec<ExprId> = (0..len).map(ExprId).collect();
    for i in 0..len {
        let node = module.exprs[i].clone();
        remap[i] = match node.kind {
            ExprKind::Signal(s) => subst.get(&s).copied().unwrap_or(ExprId(i)),
            _ => fold_node(module, node.width, &node.kind, &remap),
        };
    }
    for c in &mut module.comb {
        // Keep the substituted signal's own CombAssign intact (e.g., `dup = canon` or `r = C`).
        if !subst.contains_key(&c.signal) {
            c.value = remap[c.value.0];
        }
    }
    for ff in &mut module.ffs {
        ff.next = remap[ff.next.0];
        if let Some(ar) = &mut ff.async_reset {
            ar.cond = remap[ar.cond.0];
            ar.reset_val = remap[ar.reset_val.0];
        }
    }
    for mw in &mut module.mem_writes {
        mw.addr = remap[mw.addr.0];
        mw.data = remap[mw.data.0];
        mw.enable = remap[mw.enable.0];
    }
    for mw in &mut module.comb_mem_writes {
        mw.addr = remap[mw.addr.0];
        mw.data = remap[mw.data.0];
        mw.enable = remap[mw.enable.0];
    }
    for p in &mut module.properties {
        p.cond = remap[p.cond.0];
        p.en = remap[p.en.0];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CombAssign, SignalKind};

    #[test]
    fn resolve_self_slices_ignores_overlapping_self_refs_without_blowup() {
        let mut m = Module::new("self_slice_guard");
        let in_a = m.add_signal("in_a", 8, false, SignalKind::Input);
        let sig = m.add_signal("w", 16, false, SignalKind::Wire);
        let sig_e = m.sig_expr(sig);
        let in_e = m.sig_expr(in_a);
        let hi_self = m.slice(sig_e, 15, 8);
        let lo_self = m.slice(sig_e, 7, 0);
        let hi_expr = m.intern(8, ExprKind::Or(hi_self, in_e));
        let lo_expr = m.intern(8, ExprKind::Or(lo_self, in_e));
        let root = m.concat(vec![hi_expr, lo_expr]);
        m.comb.push(CombAssign {
            signal: sig,
            value: root,
        });
        let before = m.exprs.len();
        resolve_self_slices(&mut m);
        assert!(
            m.exprs.len() <= before + 64,
            "self-referential slices must not blow up expression arena: before={before} after={}",
            m.exprs.len()
        );
    }

    #[test]
    fn resolve_self_slices_forwards_disjoint_slices() {
        let mut m = Module::new("disjoint_slice_fwd");
        let in_a = m.add_signal("in_a", 8, false, SignalKind::Input);
        let sig = m.add_signal("w", 16, false, SignalKind::Wire);
        let sig_e = m.sig_expr(sig);
        let in_e = m.sig_expr(in_a);
        let lo_ref = m.slice(sig_e, 7, 0);
        let not_in = m.not(in_e);
        let hi_part = m.intern(8, ExprKind::Xor(lo_ref, not_in));
        let root = m.concat(vec![hi_part, in_e]);
        m.comb.push(CombAssign {
            signal: sig,
            value: root,
        });
        resolve_self_slices(&mut m);
        assert!(
            !expr_references_sig_range(&m, m.comb[0].value, sig, 15, 0),
            "disjoint slice reference should be eliminated"
        );
    }
}
