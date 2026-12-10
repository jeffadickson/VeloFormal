use crate::ast::{AssertionExpr, ElaboratedDesign, Expr, SeqRepetition, Stmt, TimingJson};
use anyhow::{anyhow, bail, Result};
use std::collections::{HashMap, HashSet};
use vf_ir::{
    AsyncReset, ClockEdge, ClockSpec, CombAssign, ConstBits, ExprId, ExprKind, Ff, MemId, MemWrite,
    Module, Property, PropertyKind, SignalId, SignalKind,
};

/// Automatic instrumentation flags used by Questa-style Formal Apps (AutoCheck & CoverCheck).
#[derive(Debug, Clone, Default)]
pub struct InstrumentOptions {
    /// Emit `cover` goals for every `if`/`else`/`case` branch (CoverCheck).
    pub branch_covers: bool,
    /// Emit assertions for `unique` / `unique0` / `priority` case & if overlap/completeness (AutoCheck).
    pub unique_priority_checks: bool,
    /// Emit assertions for out-of-bounds memory/array index accesses (AutoCheck).
    pub oob_memory_checks: bool,
    /// Emit assertions for dynamic bit-select & indexed part-select out-of-bounds (AutoCheck).
    pub oob_bitselect_checks: bool,
    /// Emit assertions for divide/modulo by zero (AutoCheck).
    pub div_zero_checks: bool,
    /// Emit assertions for unsigned & signed arithmetic add/sub/mul overflow/underflow (AutoCheck).
    pub overflow_checks: bool,
    /// Emit assertions for out-of-range shift amounts (`rhs >= width(lhs)`) (AutoCheck).
    pub shift_overflow_checks: bool,
    /// Emit formal assertions for inferred latches in `always_comb` / combinational `always @(*)` (AutoCheck).
    pub latch_checks: bool,
    /// Emit formal assertions for implicit narrowing width truncation / silent data loss (AutoCheck).
    pub truncation_checks: bool,
    /// Track multi-driver bus contention (comb+comb, seq+seq, comb+seq) into `module.lints` (AutoCheck).
    pub multi_driver_checks: bool,
    /// Tolerate combinational feedback loops during lowering and record them into `module.lints` (AutoCheck).
    pub allow_comb_loops: bool,
}

struct Lowerer {
    module: Module,
    inst: InstrumentOptions,
    mem_lo: HashMap<MemId, i32>,
    init_state_sig: Option<SignalId>,
    past_counter: usize,
    any_counter: usize,
    prop_counter: usize,
    aux_ffs: Vec<Ff>,
    inits: HashMap<SignalId, ConstBits>,
    seq_drivers: HashMap<SignalId, (ExprId, Option<ClockSpec>, Option<AsyncReset>)>,
    comb_drivers: HashMap<SignalId, ExprId>,
    /// Accumulated bit/slice continuous assignments to constant-indexed unpacked array elements.
    comb_mem_elem_drivers: HashMap<(MemId, u64), ExprId>,
    /// Signals driven by explicit `always_latch` blocks (exempt from `autocheck_inferred_latch`).
    comb_is_latch: HashSet<SignalId>,
    /// Bitmask of bits already driven by continuous assigns / combinational processes (for multi-driver lint).
    comb_bit_masks: HashMap<SignalId, (u128, bool)>,
    /// Signals already flagged as multi-driven (dedup).
    multi_driven_reported: HashSet<SignalId>,
    /// Local constant loop variables (e.g. `for (int i = 0; i < 8; i++)`).
    const_locals: HashMap<String, i64>,
    /// Local expression bindings (e.g. pure SV function parameters and return vars).
    local_exprs: HashMap<String, ExprId>,
    /// Current statement guard while lowering expressions (for OOB / div-zero / overflow checks).
    cur_guard: ExprId,
    /// Enclosing SystemVerilog block/statement label (e.g. `a_reachable: assert (...)`).
    cur_label: Option<String>,
    /// Active SVA `disable iff (cond)` condition (aborts in-flight multi-cycle sequences).
    cur_disable: Option<ExprId>,
    /// Signals tagged with Yosys `(* gclk *)` (global formal step clock; never edge-gated by `clk2fflogic`).
    gclk_sigs: HashSet<SignalId>,
    /// Active clock domain while lowering a clocked `always @(posedge/negedge clk)` block (`None` for global/comb).
    cur_clock: Option<ClockSpec>,
    /// Unpacked arrays driven by continuous assignments, lowered as per-element combinational wire signals.
    comb_mem_elems: HashMap<MemId, Vec<SignalId>>,
}

impl Lowerer {
    fn new(name: &str, inst: InstrumentOptions) -> Self {
        let mut module = Module::new(name);
        let one = module.c_bool(true);
        Self {
            module,
            inst,
            mem_lo: HashMap::new(),
            init_state_sig: None,
            past_counter: 0,
            any_counter: 0,
            prop_counter: 0,
            aux_ffs: Vec::new(),
            inits: HashMap::new(),
            seq_drivers: HashMap::new(),
            comb_drivers: HashMap::new(),
            comb_mem_elem_drivers: HashMap::new(),
            comb_is_latch: HashSet::new(),
            comb_bit_masks: HashMap::new(),
            multi_driven_reported: HashSet::new(),
            const_locals: HashMap::new(),
            local_exprs: HashMap::new(),
            cur_guard: one,
            cur_label: None,
            cur_disable: None,
            gclk_sigs: HashSet::new(),
            cur_clock: None,
            comb_mem_elems: HashMap::new(),
        }
    }

    fn lower_design(mut self, design: &ElaboratedDesign) -> Result<Module> {
        // 1. Register all signals and memories (honoring Yosys formal attributes!).
        for s in &design.signals {
            let mut kind = match s.direction.as_str() {
                "input" => SignalKind::Input,
                "output" => SignalKind::Output,
                _ => SignalKind::Wire,
            };
            let mut is_gclk = false;
            for attr in &s.attrs {
                match attr.as_str() {
                    "anyseq" | "allseq" => kind = SignalKind::AnySeq,
                    "anyconst" | "allconst" => kind = SignalKind::AnyConst,
                    "gclk" => is_gclk = true,
                    _ => {}
                }
            }
            let id = self.module.add_signal(&s.name, s.width, s.signed, kind);
            if is_gclk {
                self.module.signal_mut(id).is_clock = true;
                self.gclk_sigs.insert(id);
            }
            if let Some(init_expr) = &s.init {
                if let Some(c) = self.try_eval_const(init_expr, s.width, s.signed) {
                    self.inits.insert(id, c);
                }
            }
        }

        for m in &design.memories {
            let addr_width = if m.depth <= 1 {
                1
            } else {
                (m.depth - 1).ilog2() + 1
            };
            let id = self
                .module
                .add_memory(&m.name, addr_width, m.data_width, m.depth);
            self.mem_lo.insert(id, m.lo_index);
        }

        // Pre-scan continuous assignment LHS expressions for unpacked arrays (`assign arr[k]... = ...`)
        // so that both reads and writes of those combinational arrays resolve to per-element wire signals.
        fn collect_lhs_mem_names<'a>(expr: &'a Expr, out: &mut Vec<&'a str>) {
            match expr {
                Expr::MemSelect { value, .. } => {
                    if let Expr::Ref { name, .. } = value.as_ref() {
                        out.push(name.as_str());
                    }
                }
                Expr::BitSelect { value, .. }
                | Expr::RangeSelect { value, .. }
                | Expr::FieldSelect { value, .. } => collect_lhs_mem_names(value, out),
                Expr::Concat { operands, .. } => {
                    for op in operands {
                        collect_lhs_mem_names(op, out);
                    }
                }
                _ => {}
            }
        }
        let mut comb_mem_names: Vec<&str> = Vec::new();
        for ca in &design.assigns {
            collect_lhs_mem_names(&ca.lhs, &mut comb_mem_names);
        }
        for mname in comb_mem_names {
            if let Some(&mem_id) = self.module.mem_by_name.get(mname) {
                if !self.comb_mem_elems.contains_key(&mem_id) {
                    let mem = self.module.memory(mem_id);
                    let depth = mem.depth;
                    let dw = mem.data_width;
                    let base_name = mem.name.clone();
                    let mut elems = Vec::with_capacity(depth as usize);
                    for i in 0..depth {
                        let sig = self.module.add_signal(
                            format!("$mem_comb_{base_name}_{i}"),
                            dw,
                            false,
                            SignalKind::Wire,
                        );
                        elems.push(sig);
                    }
                    self.comb_mem_elems.insert(mem_id, elems);
                }
            }
        }

        // 2. Lower continuous assignments (`assign`, net initializers, flattened port bindings).
        let empty_env = HashMap::new();
        for ca in &design.assigns {
            let prev_src = self.module.set_current_source(Some(&ca.loc));
            let rhs = self.lower_expr(&ca.rhs, &empty_env)?;
            if let Expr::Ref { name, .. } = &ca.lhs {
                if let Some(&sid) = self.module.signal_by_name.get(name) {
                    self.module.set_signal_source(sid, &ca.loc);
                }
            }
            self.lower_comb_lhs(&ca.lhs, rhs)?;
            self.module.restore_current_source(prev_src);
        }

        // 3. Lower procedural blocks (`initial`, `always_comb`, `always_latch`, `always_ff`, `always`).
        for proc in &design.processes {
            match proc.kind.as_str() {
                "initial" => self.lower_initial(&proc.body)?,
                "always_comb" => self.lower_comb_proc(&proc.body, false)?,
                "always_latch" => self.lower_comb_proc(&proc.body, true)?,
                "always_ff" => self.lower_seq_proc(&proc.body)?,
                "always" => self.lower_always(&proc.body)?,
                _ => {}
            }
        }

        // 4. Finalize signal kinds, FFs, combinational assigns, and init values.
        for (&sig, init) in &self.inits {
            self.module.signal_mut(sig).init = Some(init.clone());
        }

        for (sig, (next, clock, async_reset)) in std::mem::take(&mut self.seq_drivers) {
            let s = self.module.signal_mut(sig);
            if s.kind == SignalKind::Wire {
                s.kind = SignalKind::Reg;
            }
            let init = self.inits.get(&sig).cloned();
            self.module.ffs.push(Ff {
                signal: sig,
                next,
                init,
                clock,
                async_reset,
            });
        }

        let mut comb_mem_entries: Vec<((MemId, u64), ExprId)> =
            std::mem::take(&mut self.comb_mem_elem_drivers)
                .into_iter()
                .collect();
        comb_mem_entries.sort_by_key(|((m, idx), _)| (m.0, *idx));
        for ((mem_id, addr_idx), val) in comb_mem_entries {
            let mem = self.module.memory(mem_id);
            let aw = mem.addr_width;
            let dw = mem.data_width;
            let addr = self.module.c_u64(aw, addr_idx);
            let data = self.module.resize(val, dw, false);
            let enable = self.module.c_bool(true);
            self.module.comb_mem_writes.push(MemWrite {
                mem: mem_id,
                addr,
                data,
                enable,
                clock: None,
            });
        }

        let ff_sigs: HashSet<SignalId> = self.module.ffs.iter().map(|f| f.signal).collect();
        let mut comb_sigs: HashSet<SignalId> = HashSet::new();
        let mut comb_entries: Vec<(SignalId, ExprId)> =
            std::mem::take(&mut self.comb_drivers).into_iter().collect();
        comb_entries.sort_by_key(|(s, _)| s.0);
        for (sig, raw_val) in comb_entries {
            if ff_sigs.contains(&sig) {
                if self.inst.multi_driver_checks {
                    self.record_multi_driven(
                        sig,
                        "driven by both combinational and sequential logic",
                    );
                }
            } else {
                let w = self.module.signal(sig).width;
                let collapsed = collapse_slice_concat(&mut self.module, raw_val);
                let unfolded = unfold_self_slices(&mut self.module, collapsed, sig);
                let is_latch = self.comb_is_latch.contains(&sig);
                let final_val = if let Some(latch_cond) =
                    unassigned_path_cond(&mut self.module, unfolded, sig)
                {
                    let sname = self.module.signal(sig).name.clone();
                    if self.inst.latch_checks && !is_latch && !sname.starts_with('$') {
                        let no_latch = self.module.logic_not(latch_cond);
                        let idx = self.prop_counter;
                        self.prop_counter += 1;
                        let one = self.module.c_bool(true);
                        self.add_named_property(
                            PropertyKind::Assert,
                            format!("autocheck_inferred_latch_{sname}_{idx}"),
                            no_latch,
                            one,
                            "",
                        );
                    }
                    // Model the latch hold state via an auxiliary FF per IEEE 1800 latch semantics
                    // so `topo_sort_comb()` succeeds (including `(* full_case *)` blocks like
                    // PicoRV32) and autocheck can still prove whether `latch_cond` is reachable.
                    let hold_name = format!("$latch_hold_{sname}_{}", self.aux_ffs.len());
                    let hold_sig = self.module.add_signal(hold_name, w, false, SignalKind::Reg);
                    let hold_e = self.module.sig_expr(hold_sig);
                    let mut cache = HashMap::new();
                    let replaced =
                        replace_sig_in_expr(&mut self.module, unfolded, sig, hold_e, &mut cache);
                    self.aux_ffs.push(Ff {
                        signal: hold_sig,
                        next: replaced,
                        init: self.inits.get(&sig).cloned(),
                        clock: None,
                        async_reset: None,
                    });
                    replaced
                } else {
                    unfolded
                };
                comb_sigs.insert(sig);
                self.module.comb.push(CombAssign {
                    signal: sig,
                    value: final_val,
                });
            }
        }

        for ff in std::mem::take(&mut self.aux_ffs) {
            self.module.ffs.push(ff);
        }

        // Undriven internal `reg`/`logic` variables (!is_net, not top-level ports, not
        // explicitly marked anyseq) retain their initial value across cycles:
        // - with an explicit initializer `c`: constant `c`
        // - without an initializer (e.g. riscv-formal `rvformal_rand_const_reg`): `AnyConst`
        for s_decl in &design.signals {
            if s_decl.is_net {
                continue;
            }
            if let Some(sig) = self.module.find_signal(&s_decl.name) {
                if ff_sigs.contains(&sig) || comb_sigs.contains(&sig) {
                    continue;
                }
                if self.module.signal(sig).kind == SignalKind::Wire {
                    if let Some(init_c) = self.inits.get(&sig).cloned() {
                        let c_expr = self.module.intern(init_c.width, ExprKind::Const(init_c));
                        self.module.comb.push(CombAssign {
                            signal: sig,
                            value: c_expr,
                        });
                    } else {
                        self.module.signal_mut(sig).kind = SignalKind::AnyConst;
                    }
                }
            }
        }

        vf_ir::opt::resolve_self_slices(&mut self.module);
        if self.inst.allow_comb_loops {
            let loops = self.module.break_comb_loops();
            for cyc in loops {
                let sig = cyc.first().cloned().unwrap_or_default();
                let path = cyc.join(" -> ");
                self.module.lints.push(vf_ir::StructuralLint {
                    category: "comb_loop".into(),
                    signal: sig,
                    message: format!("combinational feedback loop: {path}"),
                    is_bug: true,
                });
            }
        }
        self.module
            .topo_sort_comb()
            .map_err(|e| anyhow!(e))?;
        vf_ir::opt::optimize(&mut self.module);
        Ok(self.module)
    }

    fn record_multi_driven(&mut self, sig: SignalId, reason: &str) {
        let name = self.module.signal(sig).name.clone();
        if name.starts_with('$') {
            return;
        }
        if self.multi_driven_reported.insert(sig) {
            self.module.lints.push(vf_ir::StructuralLint {
                category: "multi_driven".into(),
                signal: name.clone(),
                message: format!("signal '{name}' has multiple drivers ({reason})"),
                is_bug: true,
            });
        }
    }

    fn normalize_mem_addr(&mut self, mem_id: MemId, addr_raw: ExprId, aw: u32) -> ExprId {
        let lo_idx = self.mem_lo.get(&mem_id).copied().unwrap_or(0);
        if lo_idx == 0 {
            addr_raw
        } else {
            let rw = self.module.width(addr_raw).max(aw + 1).max(32);
            let a = self.module.resize(addr_raw, rw, false);
            let lo_c = self.module.c_u64(rw, lo_idx as i64 as u64);
            self.module.intern(rw, ExprKind::Sub(a, lo_c))
        }
    }

    fn record_comb_driver_bits(&mut self, sig: SignalId, hi: u32, lo: u32, reason: &str) {
        if !self.inst.multi_driver_checks {
            return;
        }
        let (hi, lo) = if hi >= lo { (hi, lo) } else { (lo, hi) };
        let width = self.module.signal(sig).width;
        let is_wide = width > 128 || hi >= 128;
        let bit_mask: u128 = if is_wide {
            u128::MAX
        } else {
            let span = hi - lo + 1;
            let raw = if span >= 128 {
                u128::MAX
            } else {
                (1u128 << span) - 1
            };
            raw << lo
        };
        let entry = self.comb_bit_masks.entry(sig).or_insert((0, false));
        let overlap = if is_wide || entry.1 {
            entry.0 != 0 || entry.1
        } else {
            (entry.0 & bit_mask) != 0
        };
        entry.0 |= bit_mask;
        entry.1 |= is_wide;
        if overlap {
            self.record_multi_driven(sig, reason);
        }
    }

    fn lower_comb_lhs(&mut self, lhs: &Expr, rhs: ExprId) -> Result<()> {
        match lhs {
            Expr::Const { .. } => Ok(()),
            Expr::Ref { name, width, .. } => {
                let sig = self
                    .module
                    .find_signal(name)
                    .ok_or_else(|| anyhow!("unknown signal in LHS: {name}"))?;
                let val = self.module.resize(rhs, *width, false);
                self.record_comb_driver_bits(sig, width.saturating_sub(1), 0, "overlapping combinational drivers");
                self.comb_drivers.insert(sig, val);
                Ok(())
            }
            Expr::Concat { operands, .. } => {
                let total_w: u32 = operands.iter().map(|o| o.width()).sum();
                if total_w == 0 {
                    return Ok(());
                }
                let rhs = self.module.resize(rhs, total_w, false);
                let mut offset = total_w;
                for op in operands {
                    let w = op.width();
                    if w == 0 {
                        continue;
                    }
                    offset -= w;
                    let slice = self.module.slice(rhs, offset + w - 1, offset);
                    self.lower_comb_lhs(op, slice)?;
                }
                Ok(())
            }
            Expr::FieldSelect { .. }
            | Expr::BitSelect { .. }
            | Expr::RangeSelect { .. }
            | Expr::MemSelect { .. } => {
                if let Some((sig, hi, lo)) = self.resolve_const_lhs_slice(lhs) {
                    self.record_comb_driver_bits(sig, hi, lo, "overlapping continuous slice/field assignments");
                    let base = self
                        .comb_drivers
                        .get(&sig)
                        .copied()
                        .unwrap_or_else(|| self.module.c_u64(self.module.signal(sig).width, 0));
                    let updated = self.module.update_slice(base, hi, lo, rhs);
                    self.comb_drivers.insert(sig, updated);
                    return Ok(());
                }
                // Dynamic bit-select on a signal: `assign vec[idx] = rhs;`
                if let Expr::BitSelect {
                    width,
                    value,
                    selector,
                    range_left,
                    range_right,
                    ..
                } = lhs
                {
                    if let Expr::Ref { name, .. } = value.as_ref() {
                        if let Some(sig) = self.module.find_signal(name) {
                            let empty_env = HashMap::new();
                            let sel_e = self.lower_expr(selector, &empty_env)?;
                            let sig_w = self.module.signal(sig).width;
                            let elem_w = (*width).max(1);
                            let n_elems = (sig_w / elem_w).max(1);
                            let sel_w = self.module.width(sel_e);
                            let mut cur = self
                                .comb_drivers
                                .get(&sig)
                                .copied()
                                .unwrap_or_else(|| self.module.c_u64(sig_w, 0));
                            let rhs_sized = self.module.resize(rhs, elem_w, false);
                            let rl = range_left.unwrap_or((n_elems as i64).saturating_sub(1));
                            let rr = range_right.unwrap_or(0);
                            for idx_i in 0..n_elems {
                                let raw_idx = if rl >= rr {
                                    rr + idx_i as i64
                                } else {
                                    rr - idx_i as i64
                                };
                                let c_idx = self.module.c_u64(sel_w, raw_idx as u64);
                                let hit = self.module.eq(sel_e, c_idx, false);
                                let lo = idx_i * elem_w;
                                let hi = lo + elem_w - 1;
                                let updated = self.module.update_slice(cur, hi, lo, rhs_sized);
                                cur = self.module.mux(hit, updated, cur);
                            }
                            self.comb_drivers.insert(sig, cur);
                            return Ok(());
                        }
                    }
                }
                // Unpacked memory element bit-select: `assign mem[c][idx] = rhs;`
                if let Expr::BitSelect {
                    width,
                    value,
                    selector,
                    range_left,
                    range_right,
                    ..
                } = lhs
                {
                    if let Expr::MemSelect {
                        value: mem_val,
                        selector: mem_sel,
                        ..
                    } = value.as_ref()
                    {
                        if let Expr::Ref { name, .. } = mem_val.as_ref() {
                            if let Some(&mem_id) = self.module.mem_by_name.get(name) {
                                if let (Some(raw_addr), Some(idx)) = (
                                    self.try_eval_const(mem_sel, 32, true)
                                        .and_then(|c| c.to_u64())
                                        .map(|v| v as i32 as i64),
                                    self.try_eval_const(selector, 32, true)
                                        .and_then(|c| c.to_u64()),
                                ) {
                                    let lo_idx = self.mem_lo.get(&mem_id).copied().unwrap_or(0) as i64;
                                    let addr_idx = (raw_addr - lo_idx).max(0) as u64;
                                    let elem_idx = self.normalize_bit_index(idx as i64, *range_left, *range_right);
                                    let elem_w = (*width).max(1);
                                    let lo = elem_idx * elem_w;
                                    let hi = lo + elem_w - 1;
                                    let dw = self.module.memory(mem_id).data_width;
                                    let base = self
                                        .comb_mem_elem_drivers
                                        .get(&(mem_id, addr_idx))
                                        .copied()
                                        .unwrap_or_else(|| self.module.c_u64(dw, 0));
                                    let updated = self.module.update_slice(base, hi, lo, rhs);
                                    self.comb_mem_elem_drivers.insert((mem_id, addr_idx), updated);
                                    return Ok(());
                                }
                            }
                        }
                    }
                }
                // Unpacked memory element range-select: `assign mem[c][hi:lo] = rhs;`
                if let Expr::RangeSelect {
                    width,
                    value,
                    sel_kind,
                    left_const,
                    right_const,
                    left,
                    range_left,
                    range_right,
                    ..
                } = lhs
                {
                    if let Expr::MemSelect {
                        value: mem_val,
                        selector: mem_sel,
                        ..
                    } = value.as_ref()
                    {
                        if let Expr::Ref { name, .. } = mem_val.as_ref() {
                            if let Some(&mem_id) = self.module.mem_by_name.get(name) {
                                let eff_left_const = left_const
                                    .or_else(|| left.as_ref().and_then(|e| self.try_eval_i64(e)));
                                let slice_w = (*width).max(1);
                                let bounds = match (sel_kind.as_str(), eff_left_const, right_const) {
                                    ("simple", Some(l), Some(r)) => {
                                        let hi = self.normalize_bit_index(l, *range_left, *range_right);
                                        let lo = self.normalize_bit_index(*r, *range_left, *range_right);
                                        Some(if hi >= lo { (hi, lo) } else { (lo, hi) })
                                    }
                                    ("indexed_up", Some(base_idx), _) => {
                                        let lo = self.normalize_bit_index(base_idx, *range_left, *range_right);
                                        Some((lo + slice_w - 1, lo))
                                    }
                                    ("indexed_down", Some(base_idx), _) => {
                                        let hi = self.normalize_bit_index(base_idx, *range_left, *range_right);
                                        Some((hi, hi.saturating_add(1).saturating_sub(slice_w)))
                                    }
                                    _ => None,
                                };
                                if let (Some(raw_addr), Some((hi, lo))) = (
                                    self.try_eval_const(mem_sel, 32, true)
                                        .and_then(|c| c.to_u64())
                                        .map(|v| v as i32 as i64),
                                    bounds,
                                ) {
                                    let lo_idx = self.mem_lo.get(&mem_id).copied().unwrap_or(0) as i64;
                                    let addr_idx = (raw_addr - lo_idx).max(0) as u64;
                                    let dw = self.module.memory(mem_id).data_width;
                                    let base = self
                                        .comb_mem_elem_drivers
                                        .get(&(mem_id, addr_idx))
                                        .copied()
                                        .unwrap_or_else(|| self.module.c_u64(dw, 0));
                                    let updated = self.module.update_slice(base, hi, lo, rhs);
                                    self.comb_mem_elem_drivers.insert((mem_id, addr_idx), updated);
                                    return Ok(());
                                }
                            }
                        }
                    }
                }
                if let Expr::MemSelect {
                    value, selector, ..
                } = lhs
                {
                    if let Expr::Ref { name, .. } = value.as_ref() {
                        if let Some(&mem_id) = self.module.mem_by_name.get(name) {
                            let mem = self.module.memory(mem_id);
                            let aw = mem.addr_width;
                            let dw = mem.data_width;
                            let empty_env = HashMap::new();
                            let addr_raw = self.lower_expr(selector, &empty_env)?;
                            let addr_norm = self.normalize_mem_addr(mem_id, addr_raw, aw);
                            let addr = self.module.resize(addr_norm, aw, false);
                            let data = self.module.resize(rhs, dw, false);
                            let enable = self.module.c_bool(true);
                            self.module.comb_mem_writes.push(MemWrite {
                                mem: mem_id,
                                addr,
                                data,
                                enable,
                                clock: None,
                            });
                            return Ok(());
                        }
                    }
                    bail!("unknown memory in continuous assignment LHS")
                }
                bail!("unsupported continuous assignment LHS: {lhs:?}")
            }
            _ => bail!("unsupported continuous assignment LHS: {lhs:?}"),
        }
    }

    /// Recursively resolve nested constant `FieldSelect` / `BitSelect` / `RangeSelect` LHS
    /// expressions down to `(SignalId, hi, lo)` bit bounds on the root signal.
    fn resolve_const_lhs_slice(&self, expr: &Expr) -> Option<(SignalId, u32, u32)> {
        match expr {
            Expr::Ref { name, .. } => {
                let sig = self.module.find_signal(name)?;
                let w = self.module.signal(sig).width;
                Some((sig, w.saturating_sub(1), 0))
            }
            Expr::MemSelect {
                value, selector, ..
            } => {
                if let Expr::Ref { name, .. } = value.as_ref() {
                    if let Some(&mem_id) = self.module.mem_by_name.get(name) {
                        if let Some(elems) = self.comb_mem_elems.get(&mem_id) {
                            let raw_idx = self.try_eval_i64(selector)?;
                            let lo = *self.mem_lo.get(&mem_id).unwrap_or(&0) as i64;
                            let idx = usize::try_from(raw_idx - lo).ok()?;
                            let sig = *elems.get(idx)?;
                            let w = self.module.signal(sig).width;
                            return Some((sig, w.saturating_sub(1), 0));
                        }
                    }
                }
                None
            }
            Expr::FieldSelect {
                value,
                bit_offset,
                width,
                ..
            } => {
                let (sig, _base_hi, base_lo) = self.resolve_const_lhs_slice(value)?;
                let lo = base_lo + (*bit_offset as u32);
                let hi = lo + (*width).max(1) - 1;
                Some((sig, hi, lo))
            }
            Expr::BitSelect {
                width,
                value,
                selector,
                range_left,
                range_right,
                ..
            } => {
                let (sig, _base_hi, base_lo) = self.resolve_const_lhs_slice(value)?;
                let idx = self
                    .try_eval_const(selector, 32, true)
                    .and_then(|c| c.to_u64())?;
                let elem_idx = self.normalize_bit_index(idx as i64, *range_left, *range_right);
                let elem_w = (*width).max(1);
                let lo = base_lo + elem_idx * elem_w;
                let hi = lo + elem_w - 1;
                Some((sig, hi, lo))
            }
            Expr::RangeSelect {
                width,
                value,
                sel_kind,
                left_const,
                right_const,
                left,
                right,
                range_left,
                range_right,
                ..
            } => {
                let (sig, _base_hi, base_lo) = self.resolve_const_lhs_slice(value)?;
                let eff_left_const = left_const
                    .or_else(|| left.as_ref().and_then(|e| self.try_eval_i64(e)));
                let eff_right_const = right_const
                    .or_else(|| right.as_ref().and_then(|e| self.try_eval_i64(e)));
                let slice_w = (*width).max(1);
                match (sel_kind.as_str(), eff_left_const, eff_right_const) {
                    ("simple", Some(l), Some(r)) => {
                        let hi_rel = self.normalize_bit_index(l, *range_left, *range_right);
                        let lo_rel = self.normalize_bit_index(r, *range_left, *range_right);
                        let (hi_rel, lo_rel) = if hi_rel >= lo_rel {
                            (hi_rel, lo_rel)
                        } else {
                            (lo_rel, hi_rel)
                        };
                        Some((sig, base_lo + hi_rel, base_lo + lo_rel))
                    }
                    ("indexed_up", Some(base_idx), _) => {
                        let lo_rel = self.normalize_bit_index(base_idx, *range_left, *range_right);
                        let hi_rel = lo_rel + slice_w - 1;
                        Some((sig, base_lo + hi_rel, base_lo + lo_rel))
                    }
                    ("indexed_down", Some(base_idx), _) => {
                        let hi_rel = self.normalize_bit_index(base_idx, *range_left, *range_right);
                        let lo_rel = hi_rel.saturating_add(1).saturating_sub(slice_w);
                        Some((sig, base_lo + hi_rel, base_lo + lo_rel))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn lower_initial(&mut self, stmt: &Stmt) -> Result<()> {
        match stmt {
            Stmt::Empty => Ok(()),
            Stmt::Block { items, .. } => {
                for item in items {
                    self.lower_initial(item)?;
                }
                Ok(())
            }
            Stmt::If {
                cond,
                then,
                else_branch,
                ..
            } => {
                let cond_b = self
                    .try_eval_i64(cond)
                    .map(|v| v != 0)
                    .or_else(|| self.try_eval_const(cond, 32, false).map(|cv| !cv.is_zero()));
                if let Some(b) = cond_b {
                    if b {
                        self.lower_initial(then)?;
                    } else if let Some(eb) = else_branch {
                        self.lower_initial(eb)?;
                    }
                }
                Ok(())
            }
            Stmt::ForLoop {
                loop_var,
                init,
                stop,
                step,
                body,
                ..
            } => {
                if let (Some(var), Some(init_e), Some(stop_e), Some(step_e), Some(body_s)) =
                    (loop_var, init, stop, step, body)
                {
                    let start = self
                        .try_eval_i64(init_e)
                        .ok_or_else(|| anyhow!("non-constant initial for-loop bound"))?;
                    let prev = self.const_locals.insert(var.clone(), start);
                    for _ in 0..4096 {
                        if self.try_eval_i64(stop_e).unwrap_or(0) == 0 {
                            break;
                        }
                        self.lower_initial(body_s)?;
                        let next_val = self.eval_loop_step(var, step_e)?;
                        self.const_locals.insert(var.clone(), next_val);
                    }
                    if let Some(p) = prev {
                        self.const_locals.insert(var.clone(), p);
                    } else {
                        self.const_locals.remove(var);
                    }
                }
                Ok(())
            }
            Stmt::Assign { lhs, rhs, .. } | Stmt::Nba { lhs, rhs, .. } => {
                match lhs {
                    Expr::Ref {
                        name,
                        width,
                        signed,
                    } => {
                        if let Some(sig) = self.module.find_signal(name) {
                            if let Some(c) = self.try_eval_const(rhs, *width, *signed) {
                                self.inits.insert(sig, c);
                            }
                        }
                    }
                    Expr::MemSelect {
                        value, selector, ..
                    } => {
                        if let Expr::Ref { name, .. } = value.as_ref() {
                            if let Some(&mem_id) = self.module.mem_by_name.get(name) {
                                let dw = self.module.memory(mem_id).data_width;
                                if let (Some(addr), Some(val)) = (
                                    self.try_eval_const(selector, 32, false)
                                        .and_then(|c| c.to_u64()),
                                    self.try_eval_const(rhs, dw, false),
                                ) {
                                    let lo = self.mem_lo.get(&mem_id).copied().unwrap_or(0);
                                    let norm = (addr as i64 - lo as i64) as u32;
                                    self.module.memory_mut(mem_id).init.push((norm, val));
                                }
                            }
                        }
                    }
                    Expr::Concat {
                        width, operands, ..
                    } => {
                        if let Some(c) = self.try_eval_const(rhs, *width, false) {
                            let mut offset = 0usize;
                            for op in operands {
                                let op_w = op.width() as usize;
                                if offset + op_w <= c.bits.len() {
                                    let slice = &c.bits[offset..offset + op_w];
                                    if let Expr::Ref { name, .. } = op {
                                        if let Some(sig) = self.module.find_signal(name) {
                                            self.inits
                                                .insert(sig, ConstBits::new(op_w as u32, slice));
                                        }
                                    }
                                }
                                offset += op_w;
                            }
                        }
                    }
                    _ => {}
                }
                Ok(())
            }
            Stmt::ImmediateAssert {
                assert_kind,
                cond,
                loc,
            } => {
                let init_en = self.get_or_create_initstate();
                let env = HashMap::new();
                let c = self.lower_expr(cond, &env)?;
                let c = self.module.to_bool(c);
                self.add_property(assert_kind, c, init_en, loc);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn lower_always(&mut self, stmt: &Stmt) -> Result<()> {
        if let Stmt::Timed { timing, body } = stmt {
            match timing.as_ref() {
                TimingJson::Implicit => self.lower_comb_proc(body, false),
                TimingJson::SignalEvent { edge, expr } => {
                    if edge == "none" {
                        self.lower_comb_proc(body, false)
                    } else {
                        let clk = self.extract_clock_spec(edge, expr);
                        self.lower_clocked_body(body, clk, None)
                    }
                }
                TimingJson::EventList { events } => {
                    let has_edge = events.iter().any(|e| {
                        matches!(e, TimingJson::SignalEvent { edge, .. } if edge != "none")
                    });
                    if !has_edge {
                        self.lower_comb_proc(body, false)
                    } else {
                        let (clk, async_rst) = self.extract_clock_and_async_reset(events);
                        self.lower_clocked_body(body, clk, async_rst)
                    }
                }
                TimingJson::Other => self.lower_comb_proc(body, false),
            }
        } else {
            self.lower_comb_proc(stmt, false)
        }
    }

    fn lower_seq_proc(&mut self, stmt: &Stmt) -> Result<()> {
        if let Stmt::Timed { timing, body } = stmt {
            let (clk, async_rst) = match timing.as_ref() {
                TimingJson::SignalEvent { edge, expr } => (self.extract_clock_spec(edge, expr), None),
                TimingJson::EventList { events } => self.extract_clock_and_async_reset(events),
                _ => (None, None),
            };
            self.lower_clocked_body(body, clk, async_rst)
        } else {
            self.lower_clocked_body(stmt, None, None)
        }
    }

    fn extract_clock_spec(&mut self, edge: &str, expr: &Expr) -> Option<ClockSpec> {
        if let Expr::Ref { name, .. } = expr {
            if let Some(sig) = self.module.find_signal(name) {
                self.module.signal_mut(sig).is_clock = true;
                if self.gclk_sigs.contains(&sig) {
                    return None;
                }
                let e = if edge == "negedge" {
                    ClockEdge::NegEdge
                } else {
                    ClockEdge::PosEdge
                };
                return Some(ClockSpec { signal: sig, edge: e });
            }
        }
        None
    }

    fn looks_like_reset_name(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        let leaf = lower.rsplit('.').next().unwrap_or(&lower);
        leaf.contains("rst") || leaf.contains("reset") || leaf.contains("clr") || leaf == "arst"
    }

    fn looks_like_clock_name(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        let leaf = lower.rsplit('.').next().unwrap_or(&lower);
        leaf.contains("clk") || leaf.contains("clock")
    }

    fn extract_clock_and_async_reset(
        &mut self,
        events: &[TimingJson],
    ) -> (Option<ClockSpec>, Option<(SignalId, bool)>) {
        if events.len() == 2 {
            if let (
                TimingJson::SignalEvent { edge: e0, expr: x0 },
                TimingJson::SignalEvent { edge: e1, expr: x1 },
            ) = (&events[0], &events[1])
            {
                if ((e0 == "posedge" && e1 == "negedge") || (e0 == "negedge" && e1 == "posedge"))
                    && matches!((x0, x1), (Expr::Ref { name: n0, .. }, Expr::Ref { name: n1, .. }) if n0 == n1)
                {
                    return (self.extract_clock_spec("edge", x0), None);
                }
                // Detect reversed order `@(negedge rst_n or posedge clk)` where event 0 is reset
                // and event 1 is clock!
                if let (Expr::Ref { name: n0, .. }, Expr::Ref { name: n1, .. }) = (x0, x1) {
                    if Self::looks_like_reset_name(n0) && Self::looks_like_clock_name(n1) {
                        let clk = self.extract_clock_spec(e1, x1);
                        let async_rst = self
                            .module
                            .find_signal(n0)
                            .map(|sig| (sig, e0 == "negedge"));
                        return (clk, async_rst);
                    }
                }
            }
        }
        let mut clk = None;
        let mut async_rst = None;
        for (idx, ev) in events.iter().enumerate() {
            if let TimingJson::SignalEvent { edge, expr } = ev {
                if idx == 0 {
                    clk = self.extract_clock_spec(edge, expr);
                } else if let Expr::Ref { name, .. } = expr {
                    if let Some(sig) = self.module.find_signal(name) {
                        let active_low = edge == "negedge";
                        async_rst = Some((sig, active_low));
                    }
                }
            }
        }
        (clk, async_rst)
    }

    fn lower_comb_proc(&mut self, stmt: &Stmt, is_latch: bool) -> Result<()> {
        let mut env: HashMap<SignalId, ExprId> = HashMap::new();
        let mut nba_writes: HashMap<SignalId, ExprId> = HashMap::new();
        let mut mem_writes: Vec<MemWrite> = Vec::new();
        let en = self.module.c_bool(true);
        self.lower_stmt(stmt, en, &mut env, &mut nba_writes, &mut mem_writes, false, None)?;
        self.module.comb_mem_writes.extend(mem_writes);
        for (sig, val) in nba_writes {
            env.entry(sig).or_insert(val);
        }

        // Deterministic signal order for reproducible property names and IR ids.
        let mut entries: Vec<(SignalId, ExprId)> = env.into_iter().collect();
        entries.sort_by_key(|(s, _)| s.0);

        for (sig, raw_val) in entries {
            let w = self.module.signal(sig).width;
            let val = collapse_slice_concat(&mut self.module, raw_val);
            if is_latch {
                self.comb_is_latch.insert(sig);
            }
            let (merged, driven_ranges) = if let Some(&prev) = self.comb_drivers.get(&sig) {
                merge_comb_slice_driver(&mut self.module, sig, prev, val)
            } else {
                let ranges = driven_bit_ranges(&self.module, sig, val, w);
                (val, ranges)
            };
            for (hi, lo) in driven_ranges {
                self.record_comb_driver_bits(sig, hi, lo, "overlapping combinational drivers");
            }
            self.comb_drivers.insert(sig, merged);
        }
        Ok(())
    }

    fn lower_clocked_body(
        &mut self,
        stmt: &Stmt,
        clock: Option<ClockSpec>,
        async_rst: Option<(SignalId, bool)>,
    ) -> Result<()> {
        let mut blocking_env: HashMap<SignalId, ExprId> = HashMap::new();
        let mut nba_writes: HashMap<SignalId, ExprId> = HashMap::new();
        let mut mem_writes: Vec<MemWrite> = Vec::new();
        let en = self.module.c_bool(true);
        let prev_clock = self.cur_clock;
        self.cur_clock = clock;
        let stmt_res = self.lower_stmt(
            stmt,
            en,
            &mut blocking_env,
            &mut nba_writes,
            &mut mem_writes,
            true,
            clock,
        );
        self.cur_clock = prev_clock;
        stmt_res?;

        // If the clocked block declared an async reset sensitivity (e.g. `posedge clk or negedge rst_n`),
        // extract the reset condition + reset value from the top-level `if` when present so `async2sync`
        // can model immediate asynchronous reset accurately (supporting both `if (!rst_n) rst else norm`
        // and inverted `if (rst_n) norm else rst`, without duplicating assertions/covers/aux_ffs).
        let mut arst_vals: HashMap<SignalId, AsyncReset> = HashMap::new();
        if let Some((rst_sig, active_low)) = async_rst {
            let rst_e = self.module.sig_expr(rst_sig);
            let rst_cond = if active_low {
                self.module.logic_not(rst_e)
            } else {
                self.module.to_bool(rst_e)
            };
            if let Some(Stmt::If {
                cond,
                then,
                else_branch,
                ..
            }) = unwrap_single_stmt(stmt)
            {
                // Detect inverted branch polarity: `if (rst_n) normal else reset` when `active_low`,
                // or `if (!rst) normal else reset` when `!active_low`.
                let rst_name = self.module.signal(rst_sig).name.as_str();
                let cond_is_bare_rst = matches!(cond, Expr::Ref { name, .. } if name == rst_name);
                let cond_is_not_rst = matches!(
                    cond,
                    Expr::Unary { op, operand, .. }
                        if matches!(op.as_str(), "LogicalNot" | "BitwiseNot")
                            && matches!(operand.as_ref(), Expr::Ref { name, .. } if name == rst_name)
                );
                let use_else = (active_low && cond_is_bare_rst) || (!active_low && cond_is_not_rst);
                let reset_stmt_opt: Option<&Stmt> = if use_else {
                    else_branch.as_deref()
                } else {
                    Some(then.as_ref())
                };
                if let Some(reset_stmt) = reset_stmt_opt {
                    let saved_props_len = self.module.properties.len();
                    let saved_aux_len = self.aux_ffs.len();
                    let mut rst_env = HashMap::new();
                    let mut rst_nba = HashMap::new();
                    let mut dummy_mw = Vec::new();
                    let _ = self.lower_stmt(
                        reset_stmt,
                        rst_cond,
                        &mut rst_env,
                        &mut rst_nba,
                        &mut dummy_mw,
                        true,
                        clock,
                    );
                    // Discard any duplicate properties or aux FFs created during reset-value extraction.
                    self.module.properties.truncate(saved_props_len);
                    self.aux_ffs.truncate(saved_aux_len);
                    for (sig, val) in rst_nba.into_iter().chain(rst_env) {
                        arst_vals.insert(
                            sig,
                            AsyncReset {
                                cond: rst_cond,
                                reset_val: val,
                            },
                        );
                    }
                }
            }
        }

        let mut driven_in_this_block: HashSet<SignalId> = HashSet::new();
        for (sig, val) in nba_writes {
            let arst = arst_vals.remove(&sig);
            // `Stmt::Nba` already lowered its RHS against `blocking_env`, so do NOT substitute
            // `blocking_env` a second time (which would double-apply `a = a + 1; a <= a + 2;`).
            let _ = blocking_env.remove(&sig);
            if self.inst.multi_driver_checks && self.seq_drivers.contains_key(&sig) {
                self.record_multi_driven(sig, "driven by multiple clocked always blocks");
            }
            driven_in_this_block.insert(sig);
            self.seq_drivers.insert(sig, (val, clock, arst));
        }
        for (sig, val) in blocking_env {
            let arst = arst_vals.remove(&sig);
            if self.inst.multi_driver_checks
                && !driven_in_this_block.contains(&sig)
                && self.seq_drivers.contains_key(&sig)
            {
                self.record_multi_driven(sig, "driven by multiple clocked always blocks");
            }
            self.seq_drivers.entry(sig).or_insert((val, clock, arst));
        }
        self.module.mem_writes.extend(mem_writes);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_stmt(
        &mut self,
        stmt: &Stmt,
        guard: ExprId,
        env: &mut HashMap<SignalId, ExprId>,
        nba: &mut HashMap<SignalId, ExprId>,
        mem_writes: &mut Vec<MemWrite>,
        is_clocked: bool,
        clock: Option<ClockSpec>,
    ) -> Result<()> {
        match stmt {
            Stmt::Empty => Ok(()),
            Stmt::Block { label, items } => {
                let saved_label = self.cur_label.clone();
                if let Some(l) = label.as_ref().filter(|s| !s.is_empty()) {
                    self.cur_label = Some(l.clone());
                }
                for item in items {
                    self.lower_stmt(item, guard, env, nba, mem_writes, is_clocked, clock)?;
                }
                self.cur_label = saved_label;
                Ok(())
            }
            Stmt::Timed { body, .. } => {
                self.lower_stmt(body, guard, env, nba, mem_writes, is_clocked, clock)
            }
            Stmt::Assign { loc, lhs, rhs } => {
                let prev_src = self.module.set_current_source(Some(loc));
                if let Expr::Ref { name, .. } = lhs {
                    if let Some(&sid) = self.module.signal_by_name.get(name) {
                        self.module.set_signal_source(sid, loc);
                    }
                }
                let val = self.lower_expr(rhs, env)?;
                let res = self.apply_write(lhs, val, guard, env, None, mem_writes, false, clock);
                self.module.restore_current_source(prev_src);
                res
            }
            Stmt::Nba { loc, lhs, rhs } => {
                let prev_src = self.module.set_current_source(Some(loc));
                if let Expr::Ref { name, .. } = lhs {
                    if let Some(&sid) = self.module.signal_by_name.get(name) {
                        self.module.set_signal_source(sid, loc);
                    }
                }
                let val = self.lower_expr(rhs, env)?;
                let res = self.apply_write(lhs, val, guard, nba, Some(env), mem_writes, true, clock);
                self.module.restore_current_source(prev_src);
                res
            }
            Stmt::If {
                check,
                loc,
                cond,
                then,
                else_branch,
            } => {
                let prev_src = self.module.set_current_source(Some(loc));
                if let Some(const_cond) = self.try_eval_i64(cond) {
                    let res = if const_cond != 0 {
                        self.lower_stmt(then, guard, env, nba, mem_writes, is_clocked, clock)
                    } else if let Some(eb) = else_branch {
                        self.lower_stmt(eb, guard, env, nba, mem_writes, is_clocked, clock)
                    } else {
                        Ok(())
                    };
                    self.module.restore_current_source(prev_src);
                    return res;
                }
                let saved_g = self.cur_guard;
                self.cur_guard = guard;
                let cond_raw = self.lower_expr(cond, env)?;
                let cond_b = self.module.to_bool(cond_raw);
                let not_cond = self.module.logic_not(cond_b);
                let then_guard = self.module.logic_and(guard, cond_b);
                let else_guard = self.module.logic_and(guard, not_cond);
                self.module.restore_current_source(prev_src);

                if self.inst.branch_covers {
                    let one = self.module.c_bool(true);
                    let tag = if loc.is_empty() {
                        format!("branch_if_then_{}", self.prop_counter)
                    } else {
                        format!("branch_if_then@{loc}")
                    };
                    self.add_named_property(PropertyKind::Cover, tag, then_guard, one, loc);
                    let etag = if loc.is_empty() {
                        format!("branch_if_else_{}", self.prop_counter)
                    } else {
                        format!("branch_if_else@{loc}")
                    };
                    self.add_named_property(PropertyKind::Cover, etag, else_guard, one, loc);
                }

                if self.inst.unique_priority_checks
                    && (check == "Unique" || check == "Priority")
                    && else_branch.is_none()
                {
                    let tag = format!("autocheck_{check}_if_complete@{loc}");
                    self.add_named_property(PropertyKind::Assert, tag, cond_b, guard, loc);
                }

                let base_locals = self.local_exprs.clone();
                let mut then_env = env.clone();
                let mut then_nba = nba.clone();
                self.cur_guard = then_guard;
                self.lower_stmt(
                    then,
                    then_guard,
                    &mut then_env,
                    &mut then_nba,
                    mem_writes,
                    is_clocked,
                    clock,
                )?;
                let then_locals = std::mem::replace(&mut self.local_exprs, base_locals.clone());

                let mut else_env = env.clone();
                let mut else_nba = nba.clone();
                if let Some(eb) = else_branch {
                    self.cur_guard = else_guard;
                    self.lower_stmt(
                        eb,
                        else_guard,
                        &mut else_env,
                        &mut else_nba,
                        mem_writes,
                        is_clocked,
                        clock,
                    )?;
                }
                let else_locals = std::mem::replace(&mut self.local_exprs, base_locals);
                self.cur_guard = saved_g;

                self.merge_maps(cond_b, env, &then_env, &else_env, false);
                self.merge_nba_maps(cond_b, nba, &then_nba, &else_nba, &then_env, &else_env);
                if !then_locals.is_empty() || !else_locals.is_empty() {
                    let mut merged_locals = std::mem::take(&mut self.local_exprs);
                    self.merge_local_maps(cond_b, &mut merged_locals, &then_locals, &else_locals);
                    self.local_exprs = merged_locals;
                }
                Ok(())
            }
            Stmt::Case {
                check,
                loc,
                case_kind,
                expr,
                items,
                default,
            } => {
                let saved_g = self.cur_guard;
                self.cur_guard = guard;
                let sel = self.lower_expr(expr, env)?;
                let sel_signed = expr.is_signed();

                let base_env = env.clone();
                let base_nba = nba.clone();
                let base_locals = self.local_exprs.clone();

                let mut branch_results: Vec<(
                    ExprId,
                    HashMap<SignalId, ExprId>,
                    HashMap<SignalId, ExprId>,
                    HashMap<String, ExprId>,
                )> = Vec::new();
                let mut unmatched = guard;
                let mut any_match = self.module.c_bool(false);
                let mut overlap = self.module.c_bool(false);

                for (idx, item) in items.iter().enumerate() {
                    let mut item_match = self.module.c_bool(false);
                    for e in &item.exprs {
                        let eq = self.lower_case_match(case_kind, sel, sel_signed, e, &base_env)?;
                        item_match = self.module.logic_or(item_match, eq);
                    }
                    let dup = self.module.logic_and(any_match, item_match);
                    overlap = self.module.logic_or(overlap, dup);
                    any_match = self.module.logic_or(any_match, item_match);

                    let branch_guard = self.module.logic_and(unmatched, item_match);
                    let not_match = self.module.logic_not(item_match);
                    unmatched = self.module.logic_and(unmatched, not_match);

                    if self.inst.branch_covers {
                        let one = self.module.c_bool(true);
                        let tag = format!("branch_case_item_{idx}@{loc}");
                        self.add_named_property(PropertyKind::Cover, tag, branch_guard, one, loc);
                    }

                    let mut b_env = base_env.clone();
                    let mut b_nba = base_nba.clone();
                    self.local_exprs = base_locals.clone();
                    self.cur_guard = branch_guard;
                    self.lower_stmt(
                        &item.body,
                        branch_guard,
                        &mut b_env,
                        &mut b_nba,
                        mem_writes,
                        is_clocked,
                        clock,
                    )?;
                    let b_locals = std::mem::take(&mut self.local_exprs);
                    branch_results.push((item_match, b_env, b_nba, b_locals));
                }

                if self.inst.unique_priority_checks {
                    if check == "Unique" || check == "Unique0" {
                        let no_overlap = self.module.logic_not(overlap);
                        let tag = format!("autocheck_{check}_case_overlap@{loc}");
                        self.add_named_property(PropertyKind::Assert, tag, no_overlap, guard, loc);
                    }
                    if (check == "Unique" || check == "Priority") && default.is_none() {
                        let tag = format!("autocheck_{check}_case_complete@{loc}");
                        self.add_named_property(PropertyKind::Assert, tag, any_match, guard, loc);
                    }
                }

                let mut cur_env = base_env.clone();
                let mut cur_nba = base_nba.clone();
                let mut cur_locals = base_locals.clone();
                if let Some(def) = default {
                    if self.inst.branch_covers {
                        let one = self.module.c_bool(true);
                        let tag = format!("branch_case_default@{loc}");
                        self.add_named_property(PropertyKind::Cover, tag, unmatched, one, loc);
                    }
                    self.local_exprs = base_locals;
                    self.cur_guard = unmatched;
                    self.lower_stmt(
                        def,
                        unmatched,
                        &mut cur_env,
                        &mut cur_nba,
                        mem_writes,
                        is_clocked,
                        clock,
                    )?;
                    cur_locals = std::mem::take(&mut self.local_exprs);
                } else if !branch_results.is_empty()
                    && (case_kind == "normal" || case_kind == "case")
                {
                    // Check if constant case items statically cover all 2^sel_w values.
                    let sel_w = self.module.width(sel);
                    if sel_w <= 10 {
                        let mut covered = std::collections::HashSet::new();
                        for item in items {
                            for e in &item.exprs {
                                if let Some(c) = self.try_eval_const(e, sel_w, sel_signed) {
                                    if let Some(v) = c.to_u64() {
                                        covered.insert(v);
                                    }
                                }
                            }
                        }
                        if covered.len() == (1usize << sel_w) {
                            let (_, last_env, last_nba, last_locals) = branch_results.pop().unwrap();
                            cur_env = last_env;
                            cur_nba = last_nba;
                            cur_locals = last_locals;
                        }
                    }
                }
                self.cur_guard = saved_g;

                for (cond, b_env, b_nba, b_locals) in branch_results.into_iter().rev() {
                    let prev_env = cur_env.clone();
                    let prev_nba = cur_nba.clone();
                    self.merge_maps(cond, &mut cur_env, &b_env, &prev_env, false);
                    self.merge_nba_maps(cond, &mut cur_nba, &b_nba, &prev_nba, &b_env, &prev_env);
                    if !b_locals.is_empty() || !cur_locals.is_empty() {
                        let prev_locals = cur_locals.clone();
                        self.merge_local_maps(cond, &mut cur_locals, &b_locals, &prev_locals);
                    }
                }

                *env = cur_env;
                *nba = cur_nba;
                self.local_exprs = cur_locals;
                Ok(())
            }
            Stmt::ForLoop {
                loc,
                loop_var,
                init,
                stop,
                step,
                body,
            } => {
                let (Some(var), Some(init_e), Some(stop_e), Some(step_e), Some(body_s)) =
                    (loop_var, init, stop, step, body)
                else {
                    bail!("procedural for-loop at {loc} could not be statically unrolled");
                };
                let start = self
                    .try_eval_i64(init_e)
                    .ok_or_else(|| anyhow!("non-constant for-loop initializer at {loc}"))?;
                let prev = self.const_locals.insert(var.clone(), start);
                let mut iters = 0usize;
                loop {
                    let cond_val = self.try_eval_i64(stop_e).ok_or_else(|| {
                        anyhow!("non-constant for-loop stop condition at {loc} for loop var '{var}'")
                    })?;
                    if cond_val == 0 {
                        break;
                    }
                    iters += 1;
                    if iters > 4096 {
                        bail!("procedural for-loop at {loc} exceeded 4096-iteration unroll limit");
                    }
                    self.lower_stmt(body_s, guard, env, nba, mem_writes, is_clocked, clock)?;
                    let next_val = self.eval_loop_step(var, step_e)?;
                    self.const_locals.insert(var.clone(), next_val);
                }
                if let Some(p) = prev {
                    self.const_locals.insert(var.clone(), p);
                } else {
                    self.const_locals.remove(var);
                }
                Ok(())
            }
            Stmt::RepeatLoop { count, body } => {
                for _ in 0..(*count).min(4096) {
                    self.lower_stmt(body, guard, env, nba, mem_writes, is_clocked, clock)?;
                }
                Ok(())
            }
            Stmt::ImmediateAssert {
                assert_kind,
                cond,
                loc,
            } => {
                let c = self.lower_expr(cond, env)?;
                let c = self.module.to_bool(c);
                self.add_property(assert_kind, c, guard, loc);
                Ok(())
            }
            Stmt::ConcurrentAssert {
                assert_kind,
                prop,
                loc,
            } => {
                self.lower_concurrent_assert(assert_kind, prop, guard, env, loc)?;
                Ok(())
            }
            Stmt::Return { expr } => {
                if let Some(e) = expr {
                    let v = self.lower_expr(e, env)?;
                    if let Some(ret_flag) = self.local_exprs.get("$returned").copied() {
                        let prev = self.local_exprs.get("$return").copied().unwrap_or(v);
                        let w = self.module.width(prev).max(self.module.width(v));
                        let prev_w = self.module.resize(prev, w, e.is_signed());
                        let v_w = self.module.resize(v, w, e.is_signed());
                        let merged = self.module.mux(ret_flag, prev_w, v_w);
                        self.local_exprs.insert("$return".to_string(), merged);
                        self.local_exprs
                            .insert("$returned".to_string(), self.module.c_bool(true));
                    } else {
                        self.local_exprs.insert("$return".to_string(), v);
                    }
                } else if self.local_exprs.contains_key("$returned") {
                    self.local_exprs
                        .insert("$returned".to_string(), self.module.c_bool(true));
                }
                Ok(())
            }
            Stmt::VarDecl {
                name,
                width,
                signed,
                init,
            } => {
                let w = (*width).max(1);
                let v = if let Some(init_e) = init {
                    let raw = self.lower_expr(init_e, env)?;
                    self.module.resize(raw, w, *signed)
                } else {
                    self.module.c_u64(w, 0)
                };
                self.local_exprs.insert(name.clone(), v);
                Ok(())
            }
            Stmt::ExprStmt { .. } => Ok(()),
            Stmt::Unsupported { loc } => {
                bail!("unsupported SystemVerilog statement at {loc}")
            }
        }
    }

    fn lower_case_match(
        &mut self,
        case_kind: &str,
        sel: ExprId,
        sel_signed: bool,
        pat: &Expr,
        env: &HashMap<SignalId, ExprId>,
    ) -> Result<ExprId> {
        if let Expr::ValueRange { left, right, .. } = pat {
            let lo = self.lower_expr(left, env)?;
            let hi = self.lower_expr(right, env)?;
            let both_signed = sel_signed && left.is_signed() && right.is_signed();
            let w = self
                .module
                .width(sel)
                .max(self.module.width(lo))
                .max(self.module.width(hi));
            let s = self.module.resize(sel, w, both_signed);
            let l = self.module.resize(lo, w, both_signed);
            let h = self.module.resize(hi, w, both_signed);
            let ge = self.module.intern(
                1,
                if both_signed {
                    ExprKind::Sle(l, s)
                } else {
                    ExprKind::Ule(l, s)
                },
            );
            let le = self.module.intern(
                1,
                if both_signed {
                    ExprKind::Sle(s, h)
                } else {
                    ExprKind::Ule(s, h)
                },
            );
            return Ok(self.module.logic_and(ge, le));
        }
        if case_kind == "casez" || case_kind == "casex" || case_kind == "inside" {
            if let Some((bits, mask)) = extract_wildcard_const(pat, case_kind == "casex" || case_kind == "inside") {
                let w = self.module.width(sel).max(bits.width);
                let sel_w = self.module.resize(sel, w, sel_signed);
                let val_c = self.module.c_bits(bits.resize_zext(w));
                let mask_c = self.module.c_bits(resize_mask_ones(mask, w));
                let masked_sel = self.module.intern(w, ExprKind::And(sel_w, mask_c));
                let masked_val = self.module.intern(w, ExprKind::And(val_c, mask_c));
                return Ok(self.module.intern(1, ExprKind::Eq(masked_sel, masked_val)));
            }
        }
        let ev = self.lower_expr(pat, env)?;
        Ok(self.module.eq(sel, ev, sel_signed))
    }

    fn lower_concurrent_assert(
        &mut self,
        assert_kind: &str,
        prop: &AssertionExpr,
        guard: ExprId,
        env: &HashMap<SignalId, ExprId>,
        loc: &str,
    ) -> Result<()> {
        match prop {
            AssertionExpr::Clocking { clocking, expr } => {
                let prev_clk = self.cur_clock;
                if let TimingJson::SignalEvent { edge, expr: clk } = clocking {
                    if let Some(cs) = self.extract_clock_spec(edge, clk) {
                        self.cur_clock = Some(cs);
                    }
                }
                let res = self.lower_concurrent_assert(assert_kind, expr, guard, env, loc);
                self.cur_clock = prev_clk;
                res
            }
            AssertionExpr::StrongWeak { expr } => {
                self.lower_concurrent_assert(assert_kind, expr, guard, env, loc)
            }
            AssertionExpr::DisableIff { cond, expr } => {
                let dis = self.lower_expr(cond, env)?;
                let dis_b = self.module.to_bool(dis);
                let prev_dis = self.cur_disable;
                self.cur_disable = Some(match prev_dis {
                    Some(p) => self.module.logic_or(p, dis_b),
                    None => dis_b,
                });
                let not_dis = self.module.logic_not(dis_b);
                let new_guard = self.module.logic_and(guard, not_dis);
                let res = self.lower_concurrent_assert(assert_kind, expr, new_guard, env, loc);
                self.cur_disable = prev_dis;
                res
            }
            AssertionExpr::Simple { expr, repetition } => {
                let c = self.lower_expr(expr, env)?;
                let c = self.module.to_bool(c);
                if let Some(rep) = repetition {
                    self.lower_consequent_repetition(assert_kind, c, rep, guard, loc)?;
                } else {
                    let en = self.apply_disable(guard);
                    self.add_property(assert_kind, c, en, loc);
                }
                Ok(())
            }
            AssertionExpr::SeqWithMatch { expr, repetition } => {
                if let Some(rep) = repetition {
                    let c = self.lower_assertion_bool(expr, env)?;
                    self.lower_consequent_repetition(assert_kind, c, rep, guard, loc)
                } else {
                    self.lower_concurrent_assert(assert_kind, expr, guard, env, loc)
                }
            }
            AssertionExpr::FirstMatch { expr } => {
                self.lower_concurrent_assert(assert_kind, expr, guard, env, loc)
            }
            AssertionExpr::Conditional {
                cond,
                if_expr,
                else_expr,
            } => {
                let c = self.lower_expr(cond, env)?;
                let cb = self.module.to_bool(c);
                let g_then = self.module.logic_and(guard, cb);
                self.lower_concurrent_assert(assert_kind, if_expr, g_then, env, loc)?;
                if let Some(ee) = else_expr {
                    let ncb = self.module.logic_not(cb);
                    let g_else = self.module.logic_and(guard, ncb);
                    self.lower_concurrent_assert(assert_kind, ee, g_else, env, loc)?;
                }
                Ok(())
            }
            AssertionExpr::Unary {
                op,
                expr,
                range_min,
                range_max,
            } => match op.as_str() {
                "Always" | "SAlways" => {
                    if let (Some(lo), Some(hi)) = (*range_min, *range_max) {
                        // Bounded `always [lo:hi] expr`: `expr` must hold on EVERY cycle `lo..=hi` after `guard`!
                        let mut cur_g = guard;
                        for step in 0..=hi {
                            if step > 0 {
                                cur_g = self.make_sva_delay_reg(cur_g);
                            }
                            if step >= lo {
                                self.lower_concurrent_assert(assert_kind, expr, cur_g, env, loc)?;
                            }
                        }
                        Ok(())
                    } else if let Some(lo) = *range_min {
                        let mut cur_g = guard;
                        for _ in 0..lo {
                            cur_g = self.make_sva_delay_reg(cur_g);
                        }
                        self.lower_concurrent_assert(assert_kind, expr, cur_g, env, loc)
                    } else {
                        self.lower_concurrent_assert(assert_kind, expr, guard, env, loc)
                    }
                }
                "Eventually" | "SEventually" => {
                    if let (Some(lo), Some(hi)) = (*range_min, *range_max) {
                        // Bounded `eventually [lo:hi] expr` / `s_eventually [lo:hi] expr`:
                        // `expr` must hold on AT LEAST ONE cycle in `lo..=hi` after `guard`!
                        let target = self.lower_assertion_bool(expr, env)?;
                        let d_min = lo as usize;
                        let d_max = hi.max(lo) as usize;
                        let mut prev_trig = guard;
                        let mut prev_met = if d_min == 0 {
                            target
                        } else {
                            self.module.c_bool(false)
                        };
                        if d_max == 0 {
                            let en = self.apply_disable(guard);
                            self.add_property(assert_kind, target, en, loc);
                        } else {
                            for slot in 1..=d_max {
                                let slot_trig = self.make_sva_delay_reg(prev_trig);
                                let slot_prev_met = self.make_sva_delay_reg(prev_met);
                                let met_now = if slot >= d_min {
                                    self.module.logic_or(slot_prev_met, target)
                                } else {
                                    slot_prev_met
                                };
                                if slot == d_max {
                                    let en = self.apply_disable(slot_trig);
                                    self.add_property(assert_kind, met_now, en, loc);
                                } else {
                                    prev_trig = slot_trig;
                                    prev_met = met_now;
                                }
                            }
                        }
                        return Ok(());
                    }
                    let c = self.lower_assertion_bool(expr, env)?;
                    let mapped_kind = match assert_kind {
                        "assume" => "fair",
                        _ => "live",
                    };
                    let mut eff_guard = guard;
                    if let Some(lo) = *range_min {
                        for _ in 0..lo {
                            eff_guard = self.make_sva_delay_reg(eff_guard);
                        }
                    }
                    let en = self.apply_disable(eff_guard);
                    let is_unconditional = matches!(
                        &self.module.expr(en).kind,
                        ExprKind::Const(cb) if cb.is_all_ones()
                    );
                    if is_unconditional || assert_kind == "cover" {
                        self.add_property(mapped_kind, c, en, loc);
                    } else {
                        // Guarded `req |-> s_eventually ack`: latch a sticky pending bit so a
                        // single pulse of `req` followed by `ack == 0` forever is NOT vacuously proved!
                        let pend_name = format!("$sva_ev_pend_{}", self.past_counter);
                        self.past_counter += 1;
                        let pend_sig =
                            self.module.add_signal(pend_name, 1, false, SignalKind::Reg);
                        self.module.signal_mut(pend_sig).init = Some(ConstBits::zero(1));
                        let pend_e = self.module.sig_expr(pend_sig);
                        let active = self.module.logic_or(pend_e, en);
                        let not_c = self.module.logic_not(c);
                        let still_pend_raw = self.module.logic_and(active, not_c);
                        let still_pend = self.apply_disable(still_pend_raw);
                        self.aux_ffs.push(Ff {
                            signal: pend_sig,
                            next: still_pend,
                            init: Some(ConstBits::zero(1)),
                            clock: self.cur_clock,
                            async_reset: None,
                        });
                        let done_or_idle = self.module.logic_not(still_pend);
                        let one = self.module.c_bool(true);
                        self.add_property(mapped_kind, done_or_idle, one, loc);
                    }
                    Ok(())
                }
                "Nexttime" | "SNexttime" | "NextTime" | "SNextTime" => {
                    let steps = range_min.unwrap_or(1) as usize;
                    let mut next_guard = guard;
                    for _ in 0..steps {
                        next_guard = self.make_sva_delay_reg(next_guard);
                    }
                    self.lower_concurrent_assert(assert_kind, expr, next_guard, env, loc)
                }
                "Not" => {
                    let inner = self.lower_assertion_bool(expr, env)?;
                    let negated = self.module.logic_not(inner);
                    let en = self.apply_disable(guard);
                    self.add_property(assert_kind, negated, en, loc);
                    Ok(())
                }
                other => bail!("unsupported SVA unary operator '{other}' at {loc}"),
            },
            AssertionExpr::Binary { op, left, right } => match op.as_str() {
                "OverlappedImplication" | "Implies" => {
                    let a = self.lower_assertion_bool(left, env)?;
                    let new_guard = self.module.logic_and(guard, a);
                    self.lower_concurrent_assert(assert_kind, right, new_guard, env, loc)
                }
                "NonOverlappedImplication" => {
                    let a = self.lower_assertion_bool(left, env)?;
                    let trig = self.module.logic_and(guard, a);
                    let prev_trig = self.make_sva_delay_reg(trig);
                    self.lower_concurrent_assert(assert_kind, right, prev_trig, env, loc)
                }
                "And" => {
                    let a = self.lower_assertion_bool(left, env)?;
                    let b = self.lower_assertion_bool(right, env)?;
                    let both = self.module.logic_and(a, b);
                    let en = self.apply_disable(guard);
                    self.add_property(assert_kind, both, en, loc);
                    Ok(())
                }
                "Or" => {
                    let a = self.lower_assertion_bool(left, env)?;
                    let b = self.lower_assertion_bool(right, env)?;
                    let either = self.module.logic_or(a, b);
                    let en = self.apply_disable(guard);
                    self.add_property(assert_kind, either, en, loc);
                    Ok(())
                }
                "Iff" => {
                    let a = self.lower_assertion_bool(left, env)?;
                    let b = self.lower_assertion_bool(right, env)?;
                    let eq = self.module.eq(a, b, false);
                    let en = self.apply_disable(guard);
                    self.add_property(assert_kind, eq, en, loc);
                    Ok(())
                }
                "Until" | "SUntil" | "UntilWith" | "SUntilWith" => {
                    let p = self.lower_assertion_bool(left, env)?;
                    let q = self.lower_assertion_bool(right, env)?;
                    let strong = op == "SUntil" || op == "SUntilWith";
                    let inclusive = op == "UntilWith" || op == "SUntilWith";
                    self.lower_sva_until(assert_kind, p, q, guard, strong, inclusive, loc);
                    Ok(())
                }
                "Throughout" => {
                    // `cond throughout seq`: `cond` holds on EVERY cycle while `seq` evaluates.
                    let c = self.lower_assertion_bool(left, env)?;
                    if let AssertionExpr::SeqConcat { elements } = right.as_ref() {
                        // Assert `cond` at every cycle across the bounded sequence span, then lower `right`.
                        let mut cur_en = self.apply_disable(guard);
                        self.add_property(assert_kind, c, cur_en, loc);
                        for el in elements {
                            let span = el.delay_max.unwrap_or(el.delay_min) as usize;
                            for _ in 0..span {
                                cur_en = self.make_sva_delay_reg(cur_en);
                                let step_en = self.apply_disable(cur_en);
                                self.add_property(assert_kind, c, step_en, loc);
                            }
                        }
                        self.lower_concurrent_assert(assert_kind, right, guard, env, loc)
                    } else {
                        let right_b = self.lower_assertion_bool(right, env)?;
                        let en = self.apply_disable(guard);
                        let both = self.module.logic_and(c, right_b);
                        self.add_property(assert_kind, both, en, loc);
                        Ok(())
                    }
                }
                "AcceptOn" | "SyncAcceptOn" => {
                    // `accept_on(cond) prop`: if `cond` holds, property vacuously succeeds (acts like disable iff).
                    let c = self.lower_assertion_bool(left, env)?;
                    let prev_dis = self.cur_disable;
                    self.cur_disable = Some(match prev_dis {
                        Some(d) => self.module.logic_or(d, c),
                        None => c,
                    });
                    let res = self.lower_concurrent_assert(assert_kind, right, guard, env, loc);
                    self.cur_disable = prev_dis;
                    res
                }
                "RejectOn" | "SyncRejectOn" => {
                    // `reject_on(cond) prop`: if `cond` holds while active, property immediately fails!
                    let c = self.lower_assertion_bool(left, env)?;
                    let not_c = self.module.logic_not(c);
                    let en = self.apply_disable(guard);
                    self.add_property(assert_kind, not_c, en, loc);
                    self.lower_concurrent_assert(assert_kind, right, guard, env, loc)
                }
                "OverlappedFollowedBy" => {
                    // `seq #-# prop`: match `seq` and then evaluate `prop` on the same cycle (dual of |->).
                    let a = self.lower_assertion_bool(left, env)?;
                    let new_guard = self.module.logic_and(guard, a);
                    self.lower_concurrent_assert(assert_kind, right, new_guard, env, loc)
                }
                "NonOverlappedFollowedBy" => {
                    // `seq #=# prop`: match `seq` and evaluate `prop` on the next cycle.
                    let a = self.lower_assertion_bool(left, env)?;
                    let trig = self.module.logic_and(guard, a);
                    let next_trig = self.make_sva_delay_reg(trig);
                    self.lower_concurrent_assert(assert_kind, right, next_trig, env, loc)
                }
                "Intersect" | "Within" => {
                    let a = self.lower_assertion_bool(left, env)?;
                    let b = self.lower_assertion_bool(right, env)?;
                    let both = self.module.logic_and(a, b);
                    let en = self.apply_disable(guard);
                    self.add_property(assert_kind, both, en, loc);
                    Ok(())
                }
                other => bail!("unsupported SVA binary operator '{other}' at {loc}"),
            },
            AssertionExpr::SeqConcat { elements } => {
                // Lower sequence `##d0 e0 ##d1 e1 ...` (including `##2 ack`, `##[1:3] done`, and unbounded `##[1:$] ack`).
                let prev_clk = self.cur_clock;
                let res = (|| -> Result<()> {
                    let mut cur_trig = guard;
                    for (i, el) in elements.iter().enumerate() {
                        let d_min = el.delay_min as usize;
                        let is_unbounded = el.delay_max.is_none();
                        let d_max = el.delay_max.unwrap_or(el.delay_min) as usize;
                        let is_last = i + 1 == elements.len();
                        let inner_expr = match &el.expr {
                            AssertionExpr::Clocking { clocking, expr } => {
                                if let TimingJson::SignalEvent { edge, expr: clk } = clocking {
                                    if let Some(cs) = self.extract_clock_spec(edge, clk) {
                                        self.cur_clock = Some(cs);
                                    }
                                }
                                expr.as_ref()
                            }
                            other => other,
                        };

                        // Unbounded SVA range delay (`##[d_min:$] target`):
                        if is_unbounded {
                            for _ in 0..d_min {
                                cur_trig = self.make_sva_delay_reg(cur_trig);
                            }
                            let target = self.lower_assertion_bool(inner_expr, env)?;
                            if is_last && assert_kind == "cover" {
                                // Sticky armed latch: cover hits if `target` holds at ANY cycle >= d_min after trigger.
                                let arm_name = format!("$sva_unb_cov_{}", self.past_counter);
                                self.past_counter += 1;
                                let arm_sig = self.module.add_signal(arm_name, 1, false, SignalKind::Reg);
                                self.module.signal_mut(arm_sig).init = Some(ConstBits::zero(1));
                                let arm_e = self.module.sig_expr(arm_sig);
                                let armed_now = self.module.logic_or(arm_e, cur_trig);
                                let next_arm = self.apply_disable(armed_now);
                                self.aux_ffs.push(Ff {
                                    signal: arm_sig,
                                    next: next_arm,
                                    init: Some(ConstBits::zero(1)),
                                    clock: self.cur_clock,
                                    async_reset: None,
                                });
                                let en = self.apply_disable(armed_now);
                                self.add_property("cover", target, en, loc);
                                return Ok(());
                            } else if is_last {
                                // Assert/Assume `a |-> ##[d_min:$] b`: strong eventual response (liveness/fairness)!
                                let pend_name = format!("$sva_unb_pend_{}", self.past_counter);
                                self.past_counter += 1;
                                let pend_sig = self.module.add_signal(pend_name, 1, false, SignalKind::Reg);
                                self.module.signal_mut(pend_sig).init = Some(ConstBits::zero(1));
                                let pend_e = self.module.sig_expr(pend_sig);
                                let active = self.module.logic_or(pend_e, cur_trig);
                                let not_target = self.module.logic_not(target);
                                let still_pend_raw = self.module.logic_and(active, not_target);
                                let still_pend = self.apply_disable(still_pend_raw);
                                self.aux_ffs.push(Ff {
                                    signal: pend_sig,
                                    next: still_pend,
                                    init: Some(ConstBits::zero(1)),
                                    clock: self.cur_clock,
                                    async_reset: None,
                                });
                                let done_or_idle = self.module.logic_not(still_pend);
                                let one = self.module.c_bool(true);
                                let mapped = match assert_kind {
                                    "assume" => "fair",
                                    _ => "live",
                                };
                                self.add_property(mapped, done_or_idle, one, loc);
                                return Ok(());
                            } else {
                                // Intermediate `##[d_min:$] e_i` in a longer sequence: sticky arm until `e_i` fires.
                                let arm_name = format!("$sva_unb_mid_{}", self.past_counter);
                                self.past_counter += 1;
                                let arm_sig = self.module.add_signal(arm_name, 1, false, SignalKind::Reg);
                                self.module.signal_mut(arm_sig).init = Some(ConstBits::zero(1));
                                let arm_e = self.module.sig_expr(arm_sig);
                                let armed_now = self.module.logic_or(arm_e, cur_trig);
                                let next_arm = self.apply_disable(armed_now);
                                self.aux_ffs.push(Ff {
                                    signal: arm_sig,
                                    next: next_arm,
                                    init: Some(ConstBits::zero(1)),
                                    clock: self.cur_clock,
                                    async_reset: None,
                                });
                                cur_trig = self.module.logic_and(armed_now, target);
                                continue;
                            }
                        }

                        // Consequent bounded range delay (`##[d_min:d_max] target`):
                        // In IEEE 1800 SVA, `assert (a |-> ##[M:N] b)` means `b` holds on AT LEAST ONE
                        // cycle in `[M..=N]` after `a` (not all cycles!).
                        if is_last && d_min < d_max && assert_kind != "cover" {
                            let target = self.lower_assertion_bool(inner_expr, env)?;
                            let mut prev_trig = cur_trig;
                            let mut prev_met = if d_min == 0 {
                                target
                            } else {
                                self.module.c_bool(false)
                            };
                            for slot in 1..=d_max {
                                let slot_trig = self.make_sva_delay_reg(prev_trig);
                                let slot_met = self.make_sva_delay_reg(prev_met);
                                let met_now = if slot >= d_min {
                                    self.module.logic_or(slot_met, target)
                                } else {
                                    slot_met
                                };
                                if slot == d_max {
                                    let en = self.apply_disable(slot_trig);
                                    self.add_property(assert_kind, met_now, en, loc);
                                } else {
                                    prev_trig = slot_trig;
                                    prev_met = met_now;
                                }
                            }
                            return Ok(());
                        }

                        if d_min > 0 || d_max > 0 {
                            if d_min == d_max {
                                for _ in 0..d_min {
                                    cur_trig = self.make_sva_delay_reg(cur_trig);
                                }
                            } else {
                                let mut shifted = cur_trig;
                                let mut any = if d_min == 0 {
                                    cur_trig
                                } else {
                                    self.module.c_bool(false)
                                };
                                for step in 1..=d_max {
                                    shifted = self.make_sva_delay_reg(shifted);
                                    if step >= d_min {
                                        any = self.module.logic_or(any, shifted);
                                    }
                                }
                                cur_trig = any;
                            }
                        }
                        if is_last {
                            self.lower_concurrent_assert(assert_kind, inner_expr, cur_trig, env, loc)?;
                        } else {
                            let cond = self.lower_assertion_bool(inner_expr, env)?;
                            // In a consequent sequence `req |-> ##1 mid ##1 ack`, intermediate steps
                            // for assert/assume are ALSO proof obligations (not merely extra guards
                            // that make failures of `mid` vacuously pass!).
                            if assert_kind != "cover" && d_min == d_max {
                                let step_en = self.apply_disable(cur_trig);
                                self.add_property(assert_kind, cond, step_en, loc);
                            }
                            cur_trig = self.module.logic_and(cur_trig, cond);
                        }
                    }
                    Ok(())
                })();
                self.cur_clock = prev_clk;
                res
            }
            _ => bail!("unsupported concurrent assertion expression at {loc}"),
        }
    }

    fn lower_consequent_repetition(
        &mut self,
        assert_kind: &str,
        cond: ExprId,
        rep: &SeqRepetition,
        guard: ExprId,
        loc: &str,
    ) -> Result<()> {
        let min = rep.min as usize;
        match rep.kind.as_str() {
            "consecutive" => {
                if min == 0 {
                    return Ok(());
                }
                let mut cur_en = self.apply_disable(guard);
                for step in 0..min {
                    if step > 0 {
                        cur_en = self.make_sva_delay_reg(cur_en);
                    }
                    self.add_property(assert_kind, cond, cur_en, loc);
                }
                Ok(())
            }
            "goto" | "nonconsecutive" => {
                // Track active occurrence count until `min` hits of `cond` occur (checked as liveness if unbounded, or safety).
                let n = min.max(1) as u64;
                let cnt_w = (64 - n.leading_zeros()).max(2);
                let pend_name = format!("$sva_rep_pend_{}", self.past_counter);
                self.past_counter += 1;
                let pend_sig = self.module.add_signal(pend_name, 1, false, SignalKind::Reg);
                self.module.signal_mut(pend_sig).init = Some(ConstBits::zero(1));
                let pend_e = self.module.sig_expr(pend_sig);

                let cnt_name = format!("$sva_rep_cnt_{}", self.past_counter);
                self.past_counter += 1;
                let cnt_sig = self.module.add_signal(cnt_name, cnt_w, false, SignalKind::Reg);
                self.module.signal_mut(cnt_sig).init = Some(ConstBits::zero(cnt_w));
                let cnt_e = self.module.sig_expr(cnt_sig);

                let g_eff = self.apply_disable(guard);
                let active = self.module.logic_or(pend_e, g_eff);
                let one_c = self.module.c_u64(cnt_w, 1);
                let zero_c = self.module.c_u64(cnt_w, 0);
                let base_cnt = self.module.mux(g_eff, zero_c, cnt_e);
                let inc_cnt = self.module.intern(cnt_w, ExprKind::Add(base_cnt, one_c));
                let next_cnt_raw = self.module.mux(cond, inc_cnt, base_cnt);
                let target_c = self.module.c_u64(cnt_w, n);
                let reached = self.module.intern(1, ExprKind::Ule(target_c, next_cnt_raw));
                let not_reached = self.module.logic_not(reached);
                let next_pend_raw = self.module.logic_and(active, not_reached);
                let next_pend = self.apply_disable(next_pend_raw);
                let next_cnt = if let Some(dis) = self.cur_disable {
                    self.module.mux(dis, zero_c, next_cnt_raw)
                } else {
                    next_cnt_raw
                };

                self.aux_ffs.push(Ff {
                    signal: pend_sig,
                    next: next_pend,
                    init: Some(ConstBits::zero(1)),
                    clock: self.cur_clock,
                    async_reset: None,
                });
                self.aux_ffs.push(Ff {
                    signal: cnt_sig,
                    next: next_cnt,
                    init: Some(ConstBits::zero(cnt_w)),
                    clock: self.cur_clock,
                    async_reset: None,
                });

                let not_pend = self.module.logic_not(pend_e);
                let ok = self.module.logic_or(not_pend, reached);
                let one = self.module.c_bool(true);
                self.add_property("live", ok, one, loc);
                Ok(())
            }
            other => bail!("unsupported SVA repetition kind '{other}' at {loc}"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_sva_until(
        &mut self,
        assert_kind: &str,
        p: ExprId,
        q: ExprId,
        guard: ExprId,
        strong: bool,
        inclusive: bool,
        loc: &str,
    ) {
        let g_eff = self.apply_disable(guard);
        let act_name = format!("$sva_until_{}", self.past_counter);
        self.past_counter += 1;
        let act_sig = self.module.add_signal(act_name, 1, false, SignalKind::Reg);
        self.module.signal_mut(act_sig).init = Some(ConstBits::zero(1));
        let act_e = self.module.sig_expr(act_sig);

        let now_active = self.module.logic_or(act_e, g_eff);
        let not_q = self.module.logic_not(q);
        let next_act_raw = self.module.logic_and(now_active, not_q);
        let next_act = self.apply_disable(next_act_raw);
        self.aux_ffs.push(Ff {
            signal: act_sig,
            next: next_act,
            init: Some(ConstBits::zero(1)),
            clock: self.cur_clock,
            async_reset: None,
        });

        let check_en = if inclusive {
            self.apply_disable(now_active)
        } else {
            let before_q = self.module.logic_and(now_active, not_q);
            self.apply_disable(before_q)
        };
        self.add_property(assert_kind, p, check_en, loc);

        if strong {
            let not_act = self.module.logic_not(now_active);
            let done = self.module.logic_or(not_act, q);
            let one = self.module.c_bool(true);
            self.add_property("live", done, one, loc);
        }
    }

    fn apply_disable(&mut self, guard: ExprId) -> ExprId {
        if let Some(dis) = self.cur_disable {
            let not_dis = self.module.logic_not(dis);
            self.module.logic_and(guard, not_dis)
        } else {
            guard
        }
    }

    fn make_sva_delay_reg(&mut self, trig: ExprId) -> ExprId {
        let gated_in = self.apply_disable(trig);
        let delayed = self.make_past_reg(gated_in, Some(ConstBits::zero(1)));
        self.apply_disable(delayed)
    }

    fn lower_assertion_bool(
        &mut self,
        prop: &AssertionExpr,
        env: &HashMap<SignalId, ExprId>,
    ) -> Result<ExprId> {
        match prop {
            AssertionExpr::Simple { expr, repetition } => {
                let c = self.lower_expr(expr, env)?;
                let cb = self.module.to_bool(c);
                if let Some(rep) = repetition {
                    self.lower_antecedent_repetition(cb, rep)
                } else {
                    Ok(cb)
                }
            }
            AssertionExpr::SeqWithMatch { expr, repetition } => {
                let cb = self.lower_assertion_bool(expr, env)?;
                if let Some(rep) = repetition {
                    self.lower_antecedent_repetition(cb, rep)
                } else {
                    Ok(cb)
                }
            }
            AssertionExpr::FirstMatch { expr } | AssertionExpr::StrongWeak { expr } => {
                self.lower_assertion_bool(expr, env)
            }
            AssertionExpr::Unary { op, expr, .. } if op == "Not" => {
                let c = self.lower_assertion_bool(expr, env)?;
                Ok(self.module.logic_not(c))
            }
            AssertionExpr::Binary { op, left, right } if op == "And" => {
                let a = self.lower_assertion_bool(left, env)?;
                let b = self.lower_assertion_bool(right, env)?;
                Ok(self.module.logic_and(a, b))
            }
            AssertionExpr::Binary { op, left, right } if op == "Or" => {
                let a = self.lower_assertion_bool(left, env)?;
                let b = self.lower_assertion_bool(right, env)?;
                Ok(self.module.logic_or(a, b))
            }
            AssertionExpr::Binary { op, left, right } if op == "Iff" => {
                let a = self.lower_assertion_bool(left, env)?;
                let b = self.lower_assertion_bool(right, env)?;
                Ok(self.module.eq(a, b, false))
            }
            AssertionExpr::Binary { op, left, right } if op == "Throughout" => {
                let a = self.lower_assertion_bool(left, env)?;
                let b = self.lower_assertion_bool(right, env)?;
                Ok(self.module.logic_and(a, b))
            }
            AssertionExpr::Clocking { clocking, expr } => {
                let prev_clk = self.cur_clock;
                if let TimingJson::SignalEvent { edge, expr: clk } = clocking {
                    if let Some(cs) = self.extract_clock_spec(edge, clk) {
                        self.cur_clock = Some(cs);
                    }
                }
                let res = self.lower_assertion_bool(expr, env);
                self.cur_clock = prev_clk;
                res
            }
            AssertionExpr::SeqConcat { elements } => {
                // Sequence match indicator for antecedent `a ##1 b |-> c`, `a ##[1:3] b |-> c`, and `##1 a |-> b`
                let mut matched = self.module.c_bool(true);
                for el in elements.iter() {
                    let d_min = el.delay_min as usize;
                    let d_max = el.delay_max.unwrap_or(el.delay_min) as usize;
                    if d_min == d_max {
                        for _ in 0..d_min {
                            matched = self.make_sva_delay_reg(matched);
                        }
                    } else if d_max > d_min {
                        let mut shifted = matched;
                        let mut any = if d_min == 0 {
                            matched
                        } else {
                            self.module.c_bool(false)
                        };
                        for step in 1..=d_max {
                            shifted = self.make_sva_delay_reg(shifted);
                            if step >= d_min {
                                any = self.module.logic_or(any, shifted);
                            }
                        }
                        matched = any;
                    }
                    let c = self.lower_assertion_bool(&el.expr, env)?;
                    matched = self.module.logic_and(matched, c);
                }
                Ok(matched)
            }
            _ => bail!("nested temporal SVA expression not yet supported"),
        }
    }

    fn lower_antecedent_repetition(&mut self, cond: ExprId, rep: &SeqRepetition) -> Result<ExprId> {
        let min = rep.min as usize;
        match rep.kind.as_str() {
            "consecutive" => {
                if min == 0 {
                    return Ok(self.module.c_bool(true));
                }
                let mut streak = cond;
                for _ in 1..min {
                    let prev_streak = self.make_sva_delay_reg(streak);
                    streak = self.module.logic_and(prev_streak, cond);
                }
                Ok(streak)
            }
            "goto" | "nonconsecutive" => {
                let n = min.max(1) as u64;
                let cnt_w = (64 - n.leading_zeros()).max(2);
                let cnt_name = format!("$sva_ant_cnt_{}", self.past_counter);
                self.past_counter += 1;
                let cnt_sig = self.module.add_signal(cnt_name, cnt_w, false, SignalKind::Reg);
                self.module.signal_mut(cnt_sig).init = Some(ConstBits::zero(cnt_w));
                let cnt_e = self.module.sig_expr(cnt_sig);

                let one_c = self.module.c_u64(cnt_w, 1);
                let zero_c = self.module.c_u64(cnt_w, 0);
                let target_c = self.module.c_u64(cnt_w, n);
                let inc = self.module.intern(cnt_w, ExprKind::Add(cnt_e, one_c));
                let at_max = self.module.intern(1, ExprKind::Ule(target_c, cnt_e));
                let sat_inc = self.module.mux(at_max, cnt_e, inc);
                let next_raw = self.module.mux(cond, sat_inc, cnt_e);
                let next_cnt = if let Some(dis) = self.cur_disable {
                    self.module.mux(dis, zero_c, next_raw)
                } else {
                    next_raw
                };
                self.aux_ffs.push(Ff {
                    signal: cnt_sig,
                    next: next_cnt,
                    init: Some(ConstBits::zero(cnt_w)),
                    clock: self.cur_clock,
                    async_reset: None,
                });

                let cur_plus = self.module.mux(cond, sat_inc, cnt_e);
                let ge_n = self.module.intern(1, ExprKind::Ule(target_c, cur_plus));
                if rep.kind == "goto" {
                    Ok(self.module.logic_and(ge_n, cond))
                } else {
                    Ok(ge_n)
                }
            }
            other => bail!("unsupported SVA repetition kind '{other}'"),
        }
    }

    fn add_property(&mut self, kind_str: &str, cond: ExprId, en: ExprId, loc: &str) {
        let kind = match kind_str {
            "assume" => PropertyKind::Assume,
            "cover" => PropertyKind::Cover,
            "live" => PropertyKind::Live,
            "fair" => PropertyKind::Fair,
            _ => PropertyKind::Assert,
        };
        let idx = self.prop_counter;
        self.prop_counter += 1;
        let base = if let Some(lbl) = &self.cur_label {
            lbl.clone()
        } else {
            format!("{kind_str}_{idx}")
        };
        let name = if loc.is_empty() {
            base
        } else {
            format!("{base}@{loc}")
        };
        self.add_named_property(kind, name, cond, en, loc);
    }

    fn add_named_property(
        &mut self,
        kind: PropertyKind,
        name: String,
        cond: ExprId,
        en: ExprId,
        loc: &str,
    ) {
        if let Some(cspec) = self.cur_clock {
            self.module.prop_clocks.insert(name.clone(), cspec);
        }
        self.module.properties.push(Property {
            name,
            kind,
            cond,
            en,
            source: if loc.is_empty() {
                None
            } else {
                Some(loc.to_string())
            },
        });
    }

    fn merge_maps(
        &mut self,
        cond: ExprId,
        target: &mut HashMap<SignalId, ExprId>,
        then_map: &HashMap<SignalId, ExprId>,
        else_map: &HashMap<SignalId, ExprId>,
        fallback_seq: bool,
    ) {
        let mut keys: Vec<SignalId> = then_map.keys().chain(else_map.keys()).copied().collect();
        keys.sort_by_key(|k| k.0);
        keys.dedup();

        for sig in keys {
            let t = then_map
                .get(&sig)
                .copied()
                .or_else(|| target.get(&sig).copied())
                .or_else(|| {
                    if fallback_seq {
                        self.seq_drivers.get(&sig).map(|(e, _, _)| *e)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| self.module.sig_expr(sig));
            let e = else_map
                .get(&sig)
                .copied()
                .or_else(|| target.get(&sig).copied())
                .or_else(|| {
                    if fallback_seq {
                        self.seq_drivers.get(&sig).map(|(e, _, _)| *e)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| self.module.sig_expr(sig));
            let merged = self.module.mux(cond, t, e);
            target.insert(sig, merged);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn merge_nba_maps(
        &mut self,
        cond: ExprId,
        target: &mut HashMap<SignalId, ExprId>,
        then_nba: &HashMap<SignalId, ExprId>,
        else_nba: &HashMap<SignalId, ExprId>,
        then_env: &HashMap<SignalId, ExprId>,
        else_env: &HashMap<SignalId, ExprId>,
    ) {
        let mut keys: Vec<SignalId> = then_nba.keys().chain(else_nba.keys()).copied().collect();
        keys.sort_by_key(|k| k.0);
        keys.dedup();

        for sig in keys {
            let t = then_nba
                .get(&sig)
                .copied()
                .or_else(|| target.get(&sig).copied())
                .or_else(|| then_env.get(&sig).copied())
                .or_else(|| self.seq_drivers.get(&sig).map(|(e, _, _)| *e))
                .unwrap_or_else(|| self.module.sig_expr(sig));
            let e = else_nba
                .get(&sig)
                .copied()
                .or_else(|| target.get(&sig).copied())
                .or_else(|| else_env.get(&sig).copied())
                .or_else(|| self.seq_drivers.get(&sig).map(|(e, _, _)| *e))
                .unwrap_or_else(|| self.module.sig_expr(sig));
            let merged = self.module.mux(cond, t, e);
            target.insert(sig, merged);
        }
    }

    fn merge_local_maps(
        &mut self,
        cond: ExprId,
        target: &mut HashMap<String, ExprId>,
        then_map: &HashMap<String, ExprId>,
        else_map: &HashMap<String, ExprId>,
    ) {
        let mut keys: Vec<String> = then_map.keys().chain(else_map.keys()).cloned().collect();
        keys.sort();
        keys.dedup();

        for name in keys {
            match (then_map.get(&name).copied(), else_map.get(&name).copied()) {
                (Some(t), Some(e)) => {
                    let merged = self.module.mux(cond, t, e);
                    target.insert(name, merged);
                }
                (Some(t), None) => {
                    if let Some(&e) = target.get(&name) {
                        let merged = self.module.mux(cond, t, e);
                        target.insert(name, merged);
                    } else {
                        target.insert(name, t);
                    }
                }
                (None, Some(e)) => {
                    if let Some(&t) = target.get(&name) {
                        let merged = self.module.mux(cond, t, e);
                        target.insert(name, merged);
                    } else {
                        target.insert(name, e);
                    }
                }
                (None, None) => {}
            }
        }
    }

    /// Evaluate the current value of an LHS base expression for read-modify-write updates
    /// (handles signals, procedural local variables, packed struct fields, and unpacked memories).
    fn lower_lhs_base(
        &mut self,
        lhs: &Expr,
        target: &HashMap<SignalId, ExprId>,
        is_nba: bool,
    ) -> Result<ExprId> {
        if let Expr::Ref { name, width, .. } = lhs {
            if let Some(sig) = self.module.find_signal(name) {
                return Ok(target
                    .get(&sig)
                    .copied()
                    .or_else(|| {
                        if is_nba {
                            self.seq_drivers.get(&sig).map(|(e, _, _)| *e)
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| self.module.sig_expr(sig)));
            }
            if !is_nba {
                return Ok(self
                    .local_exprs
                    .get(name)
                    .copied()
                    .unwrap_or_else(|| self.module.c_u64((*width).max(1), 0)));
            }
        }
        self.lower_expr(lhs, target)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_write(
        &mut self,
        lhs: &Expr,
        rhs: ExprId,
        guard: ExprId,
        target: &mut HashMap<SignalId, ExprId>,
        read_env: Option<&HashMap<SignalId, ExprId>>,
        mem_writes: &mut Vec<MemWrite>,
        is_nba: bool,
        clock: Option<ClockSpec>,
    ) -> Result<()> {
        match lhs {
            Expr::Ref { name, width, .. } => {
                if self.local_exprs.contains_key(name) {
                    let val = self.module.resize(rhs, *width, false);
                    self.local_exprs.insert(name.clone(), val);
                    return Ok(());
                }
                if let Some(sig) = self.module.find_signal(name) {
                    let val = self.module.resize(rhs, *width, false);
                    target.insert(sig, val);
                    return Ok(());
                }
                if !is_nba {
                    // Procedural/function-local automatic variable (already type-checked by Slang).
                    let val = self.module.resize(rhs, *width, false);
                    self.local_exprs.insert(name.clone(), val);
                    return Ok(());
                }
                bail!("unknown signal in assignment LHS: {name}")
            }
            Expr::Concat { operands, .. } => {
                let total_w: u32 = operands.iter().map(|o| o.width()).sum();
                if total_w == 0 {
                    return Ok(());
                }
                let rhs = self.module.resize(rhs, total_w, false);
                let mut offset = total_w;
                for op in operands {
                    let w = op.width();
                    if w == 0 {
                        continue;
                    }
                    offset -= w;
                    let slice = self.module.slice(rhs, offset + w - 1, offset);
                    self.apply_write(op, slice, guard, target, read_env, mem_writes, is_nba, clock)?;
                }
                Ok(())
            }
            Expr::FieldSelect {
                value,
                bit_offset,
                width,
                ..
            } => {
                let base = self.lower_lhs_base(value, target, is_nba)?;
                let lo = *bit_offset as u32;
                let hi = lo + *width - 1;
                let updated = self.module.update_slice(base, hi, lo, rhs);
                self.apply_write(value, updated, guard, target, read_env, mem_writes, is_nba, clock)
            }
            Expr::BitSelect {
                width,
                value,
                selector,
                range_left,
                range_right,
                ..
            } => {
                let base = self.lower_lhs_base(value, target, is_nba)?;
                let w = self.module.width(base);
                let elem_w = (*width).max(1);
                let updated = if let Some(idx) = self
                    .try_eval_const(selector, 32, true)
                    .and_then(|c| c.to_u64())
                {
                    let elem_idx =
                        self.normalize_bit_index(idx as i64, *range_left, *range_right);
                    let lo = elem_idx * elem_w;
                    let hi = lo + elem_w - 1;
                    if hi < w {
                        self.module.update_slice(base, hi, lo, rhs)
                    } else {
                        base
                    }
                } else {
                    let num_elems = (w / elem_w).max(1);
                    let sel_env = read_env.unwrap_or(target);
                    let sel_e = self.lower_expr(selector, sel_env)?;
                    if let ExprKind::Const(c) = &self.module.expr(sel_e).kind {
                        if let Some(idx) = c.to_u64() {
                            let elem_idx =
                                self.normalize_bit_index(idx as i64, *range_left, *range_right);
                            let lo = elem_idx * elem_w;
                            let hi = lo + elem_w - 1;
                            let updated = if hi < w {
                                self.module.update_slice(base, hi, lo, rhs)
                            } else {
                                base
                            };
                            return self.apply_write(
                                value, updated, guard, target, read_env, mem_writes, is_nba, clock,
                            );
                        }
                    }
                    if self.inst.oob_bitselect_checks {
                        self.emit_bitselect_oob_check(
                            "write",
                            sel_e,
                            selector.is_signed(),
                            num_elems,
                            *range_left,
                            *range_right,
                            guard,
                        );
                    }
                    let sel_w = self.module.resize(sel_e, w, false);
                    let bit_shift = if elem_w == 1 {
                        sel_w
                    } else {
                        let ew_c = self.module.c_u64(w, elem_w as u64);
                        self.module.intern(w, ExprKind::Mul(sel_w, ew_c))
                    };
                    let elem_mask = self.module.c_bits(
                        ConstBits::new(elem_w, "1".repeat(elem_w as usize)).resize_zext(w),
                    );
                    let mask = self.module.intern(w, ExprKind::Shl(elem_mask, bit_shift));
                    let not_mask = self.module.not(mask);
                    let cleared = self.module.intern(w, ExprKind::And(base, not_mask));
                    let rhs_sized = self.module.resize(rhs, elem_w, false);
                    let rhs_zext = self.module.resize(rhs_sized, w, false);
                    let shifted = self.module.intern(w, ExprKind::Shl(rhs_zext, bit_shift));
                    self.module.intern(w, ExprKind::Or(cleared, shifted))
                };
                self.apply_write(value, updated, guard, target, read_env, mem_writes, is_nba, clock)
            }
            Expr::RangeSelect {
                width,
                value,
                sel_kind,
                left_const,
                right_const,
                left,
                right,
                range_left,
                range_right,
                ..
            } => {
                let slice_w = (*width).max(1);
                let eff_left_const = left_const
                    .or_else(|| left.as_ref().and_then(|e| self.try_eval_i64(e)));
                let eff_right_const = right_const
                    .or_else(|| right.as_ref().and_then(|e| self.try_eval_i64(e)));
                // Byte-enable memory slice write: `if (we[i]) mem[addr][hi:lo] <= data[hi:lo]`
                // Splice directly onto any pending write to the same `(mem_id, addr)` so multiple
                // conditional byte-enable writes in the same cycle don't overwrite each other.
                if let Expr::MemSelect {
                    value: mem_val,
                    selector,
                    ..
                } = value.as_ref()
                {
                    let const_bounds: Option<(u32, u32)> =
                        match (sel_kind.as_str(), eff_left_const, eff_right_const) {
                            ("simple", Some(l), Some(r)) => {
                                let hi = self.normalize_bit_index(l, *range_left, *range_right);
                                let lo = self.normalize_bit_index(r, *range_left, *range_right);
                                Some(if hi >= lo { (hi, lo) } else { (lo, hi) })
                            }
                            ("indexed_up", Some(base_idx), _) => {
                                let lo =
                                    self.normalize_bit_index(base_idx, *range_left, *range_right);
                                Some((lo + slice_w - 1, lo))
                            }
                            ("indexed_down", Some(base_idx), _) => {
                                let hi =
                                    self.normalize_bit_index(base_idx, *range_left, *range_right);
                                Some((hi, hi.saturating_add(1).saturating_sub(slice_w)))
                            }
                            _ => None,
                        };
                    if let (Some((hi, lo)), Expr::Ref { name, .. }) =
                        (const_bounds, mem_val.as_ref())
                    {
                        if let Some(&mem_id) = self.module.mem_by_name.get(name) {
                            let mem = self.module.memory(mem_id);
                            let aw = mem.addr_width;
                            let dw = mem.data_width;
                            let depth = mem.depth;
                            let mem_name = mem.name.clone();
                            let addr_raw = self.lower_expr(selector, read_env.unwrap_or(target))?;
                            let addr_norm = self.normalize_mem_addr(mem_id, addr_raw, aw);
                            if self.inst.oob_memory_checks {
                                let rw = self.module.width(addr_norm).max(aw + 1);
                                let addr_ext = self.module.resize(addr_norm, rw, false);
                                let depth_c = self.module.c_u64(rw, depth as u64);
                                let in_bounds =
                                    self.module.intern(1, ExprKind::Ult(addr_ext, depth_c));
                                let idx = self.prop_counter;
                                self.prop_counter += 1;
                                self.add_named_property(
                                    PropertyKind::Assert,
                                    format!("autocheck_oob_mem_write_{mem_name}_{idx}"),
                                    in_bounds,
                                    guard,
                                    "",
                                );
                            }
                            let addr = self.module.resize(addr_norm, aw, false);
                            if let Some(prev) = mem_writes
                                .iter_mut()
                                .rev()
                                .find(|mw| mw.mem == mem_id && mw.addr == addr)
                            {
                                let spliced = self.module.update_slice(prev.data, hi, lo, rhs);
                                prev.data = self.module.mux(guard, spliced, prev.data);
                                prev.enable = self.module.logic_or(prev.enable, guard);
                            } else {
                                let old_word =
                                    self.module.intern(dw, ExprKind::MemRead { mem: mem_id, addr });
                                let spliced = self.module.update_slice(old_word, hi, lo, rhs);
                                let data = self.module.mux(guard, spliced, old_word);
                                mem_writes.push(MemWrite {
                                    mem: mem_id,
                                    addr,
                                    data,
                                    enable: guard,
                                    clock,
                                });
                            }
                            return Ok(());
                        }
                    }
                }
                let base = self.lower_lhs_base(value, target, is_nba)?;
                let w = self.module.width(base);
                let updated_opt = match (sel_kind.as_str(), eff_left_const, eff_right_const) {
                    ("simple", Some(l), Some(r)) => {
                        let hi = self.normalize_bit_index(l, *range_left, *range_right);
                        let lo = self.normalize_bit_index(r, *range_left, *range_right);
                        let (hi, lo) = if hi >= lo { (hi, lo) } else { (lo, hi) };
                        Some(self.module.update_slice(base, hi, lo, rhs))
                    }
                    ("indexed_up", Some(base_idx), _) => {
                        let lo = self.normalize_bit_index(base_idx, *range_left, *range_right);
                        let hi = lo + slice_w - 1;
                        Some(self.module.update_slice(base, hi, lo, rhs))
                    }
                    ("indexed_down", Some(base_idx), _) => {
                        let hi = self.normalize_bit_index(base_idx, *range_left, *range_right);
                        let lo = hi.saturating_add(1).saturating_sub(slice_w);
                        Some(self.module.update_slice(base, hi, lo, rhs))
                    }
                    ("indexed_up" | "indexed_down", None, _) => {
                        if let Some(base_expr) = left.as_ref() {
                            let shift_raw = self.lower_expr(base_expr, read_env.unwrap_or(target))?;
                            let shift_w = self.module.resize(shift_raw, w, false);
                            let idx_norm = if let Some(r0) = range_right.filter(|&v| v != 0) {
                                let rc = self.module.c_u64(w, r0 as u64);
                                self.module.intern(w, ExprKind::Sub(shift_w, rc))
                            } else {
                                shift_w
                            };
                            let bit_shift = if sel_kind == "indexed_down" {
                                let off = self.module.c_u64(w, (slice_w - 1) as u64);
                                self.module.intern(w, ExprKind::Sub(idx_norm, off))
                            } else {
                                idx_norm
                            };
                            let elem_mask = self.module.c_bits(
                                ConstBits::new(slice_w, "1".repeat(slice_w as usize))
                                    .resize_zext(w),
                            );
                            let mask = self.module.intern(w, ExprKind::Shl(elem_mask, bit_shift));
                            let not_mask = self.module.not(mask);
                            let cleared = self.module.intern(w, ExprKind::And(base, not_mask));
                            let rhs_sized = self.module.resize(rhs, slice_w, false);
                            let rhs_zext = self.module.resize(rhs_sized, w, false);
                            let shifted = self.module.intern(w, ExprKind::Shl(rhs_zext, bit_shift));
                            let masked_rhs = self.module.intern(w, ExprKind::And(shifted, mask));
                            Some(self.module.intern(w, ExprKind::Or(cleared, masked_rhs)))
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some(updated) = updated_opt {
                    return self.apply_write(value, updated, guard, target, read_env, mem_writes, is_nba, clock);
                }
                bail!("unsupported range-select assignment LHS")
            }
            Expr::MemSelect {
                width,
                signed,
                value,
                selector,
                ..
            } => {
                if let Expr::Ref { name, .. } = value.as_ref() {
                    if let Some(&mem_id) = self.module.mem_by_name.get(name) {
                        let mem = self.module.memory(mem_id);
                        let aw = mem.addr_width;
                        let dw = mem.data_width;
                        let depth = mem.depth;
                        let mem_name = mem.name.clone();
                        let addr_raw = self.lower_expr(selector, read_env.unwrap_or(target))?;
                        let addr_norm = self.normalize_mem_addr(mem_id, addr_raw, aw);
                        if self.inst.oob_memory_checks {
                            let rw = self.module.width(addr_norm).max(aw + 1);
                            let addr_ext = self.module.resize(addr_norm, rw, false);
                            let depth_c = self.module.c_u64(rw, depth as u64);
                            let in_bounds = self.module.intern(1, ExprKind::Ult(addr_ext, depth_c));
                            let idx = self.prop_counter;
                            self.prop_counter += 1;
                            self.add_named_property(
                                PropertyKind::Assert,
                                format!("autocheck_oob_mem_write_{mem_name}_{idx}"),
                                in_bounds,
                                guard,
                                "",
                            );
                        }
                        let addr = self.module.resize(addr_norm, aw, false);
                        let data = self.module.resize(rhs, dw, false);
                        mem_writes.push(MemWrite {
                            mem: mem_id,
                            addr,
                            data,
                            enable: guard,
                            clock,
                        });
                        return Ok(());
                    } else if self.local_exprs.contains_key(name) {
                        let w = (*width).max(1);
                        let rhs_w = self.module.resize(rhs, w, *signed);
                        if let Some(idx) = self.try_eval_i64(selector) {
                            let elem_key = format!("{name}$elem${idx}");
                            let prev = self
                                .local_exprs
                                .get(&elem_key)
                                .copied()
                                .unwrap_or_else(|| self.module.c_u64(w, 0));
                            let updated = self.module.mux(guard, rhs_w, prev);
                            self.local_exprs.insert(elem_key, updated);
                            return Ok(());
                        }
                        let prefix = format!("{name}$elem$");
                        let sel_e = self.lower_expr(selector, read_env.unwrap_or(target))?;
                        let sel_w = self.module.width(sel_e);
                        let keys: Vec<(String, i64, ExprId)> = self
                            .local_exprs
                            .iter()
                            .filter_map(|(k, &v)| {
                                k.strip_prefix(&prefix)
                                    .and_then(|s| s.parse::<i64>().ok())
                                    .map(|idx| (k.clone(), idx, v))
                            })
                            .collect();
                        for (k, idx, prev) in keys {
                            let c_idx = self.module.c_u64(sel_w, idx as u64);
                            let hit = self.module.eq(sel_e, c_idx, false);
                            let cond = self.module.intern(1, ExprKind::And(guard, hit));
                            let updated = self.module.mux(cond, rhs_w, prev);
                            self.local_exprs.insert(k, updated);
                        }
                        return Ok(());
                    }
                }
                bail!("unknown memory in assignment LHS")
            }
            _ => bail!("unsupported assignment LHS: {lhs:?}"),
        }
    }

    fn normalize_bit_index(
        &self,
        idx: i64,
        range_left: Option<i64>,
        range_right: Option<i64>,
    ) -> u32 {
        let raw = match (range_left, range_right) {
            (Some(l), Some(r)) if l >= r => idx.saturating_sub(r),
            (Some(_l), Some(r)) => r.saturating_sub(idx),
            _ => idx,
        };
        raw.clamp(0, 65535) as u32
    }

    fn get_or_create_initstate(&mut self) -> ExprId {
        if let Some(sig) = self.init_state_sig {
            return self.module.sig_expr(sig);
        }
        let sig = self
            .module
            .add_signal("$initstate", 1, false, SignalKind::Reg);
        let one = ConstBits::one(1);
        let zero = self.module.c_bool(false);
        self.module.signal_mut(sig).init = Some(one.clone());
        self.aux_ffs.push(Ff {
            signal: sig,
            next: zero,
            init: Some(one),
            clock: None,
            async_reset: None,
        });
        self.init_state_sig = Some(sig);
        self.module.sig_expr(sig)
    }

    fn make_past_reg(&mut self, expr: ExprId, init: Option<ConstBits>) -> ExprId {
        let w = self.module.width(expr);
        let name = format!("$past_{}", self.past_counter);
        self.past_counter += 1;
        let sig = self.module.add_signal(name, w, false, SignalKind::Reg);
        if let Some(c) = &init {
            self.module.signal_mut(sig).init = Some(c.clone());
        }
        self.aux_ffs.push(Ff {
            signal: sig,
            next: expr,
            init,
            clock: self.cur_clock,
            async_reset: None,
        });
        self.module.sig_expr(sig)
    }

    fn lower_expr(&mut self, expr: &Expr, env: &HashMap<SignalId, ExprId>) -> Result<ExprId> {
        match expr {
            Expr::Const { width, bits, .. } => {
                Ok(self.module.c_bits(ConstBits::new(*width, bits.clone())))
            }
            Expr::Ref { name, width, .. } => {
                if let Some(&val) = self.const_locals.get(name) {
                    return Ok(self.module.c_bits(ConstBits::from_i64(*width, val)));
                }
                if let Some(&val) = self.local_exprs.get(name) {
                    return Ok(self.module.resize(val, *width, false));
                }
                let sig = self
                    .module
                    .find_signal(name)
                    .ok_or_else(|| anyhow!("unknown signal reference: '{name}'"))?;
                if let Some(&val) = env.get(&sig) {
                    Ok(val)
                } else {
                    Ok(self.module.sig_expr(sig))
                }
            }
            Expr::Conv {
                width,
                signed,
                operand,
            } => {
                let op_signed = operand.is_signed();
                let sign_ext = op_signed && *signed;
                let v = self.lower_expr(operand, env)?;
                let src_w = self.module.width(v);
                if self.inst.truncation_checks && src_w > *width {
                    let drop_w = src_w - *width;
                    let upper = self.module.slice(v, src_w - 1, *width);
                    let zeros = self.module.c_u64(drop_w, 0);
                    let no_loss = if op_signed {
                        let ones = self.module.c_bits(ConstBits::new(drop_w, "1".repeat(drop_w as usize)));
                        let sign_bit = self.module.slice(v, *width - 1, *width - 1);
                        let upper_zero = self.module.intern(1, ExprKind::Eq(upper, zeros));
                        let upper_ones = self.module.intern(1, ExprKind::Eq(upper, ones));
                        self.module.mux(sign_bit, upper_ones, upper_zero)
                    } else {
                        self.module.intern(1, ExprKind::Eq(upper, zeros))
                    };
                    let trivially_safe = match &self.module.expr(v).kind {
                        ExprKind::Const(c) => {
                            let hi_bits = &c.bits[..drop_w as usize];
                            if op_signed {
                                let sb = c.bits.as_bytes()[drop_w as usize] as char;
                                hi_bits.chars().all(|ch| ch == sb)
                            } else {
                                hi_bits.chars().all(|ch| ch == '0')
                            }
                        }
                        _ => false,
                    };
                    if !trivially_safe {
                        let idx = self.prop_counter;
                        self.prop_counter += 1;
                        let guard = self.cur_guard;
                        self.add_named_property(
                            PropertyKind::Assert,
                            format!("autocheck_width_truncation_{idx}"),
                            no_loss,
                            guard,
                            "",
                        );
                    }
                }
                Ok(self.module.resize(v, *width, sign_ext))
            }
            Expr::Unary {
                op,
                width,
                operand,
                ..
            } => {
                let v = self.lower_expr(operand, env)?;
                let op_signed = operand.is_signed();
                match op.as_str() {
                    "Plus" => Ok(self.module.resize(v, *width, op_signed)),
                    "Minus" => {
                        let r = self.module.resize(v, *width, op_signed);
                        Ok(self.module.intern(*width, ExprKind::Neg(r)))
                    }
                    "BitwiseNot" => {
                        let r = self.module.resize(v, *width, op_signed);
                        Ok(self.module.not(r))
                    }
                    "LogicalNot" => Ok(self.module.logic_not(v)),
                    "BitwiseAnd" => Ok(self.module.intern(1, ExprKind::RedAnd(v))),
                    "BitwiseNand" => {
                        let r = self.module.intern(1, ExprKind::RedAnd(v));
                        Ok(self.module.not(r))
                    }
                    "BitwiseOr" => Ok(self.module.intern(1, ExprKind::RedOr(v))),
                    "BitwiseNor" => {
                        let r = self.module.intern(1, ExprKind::RedOr(v));
                        Ok(self.module.not(r))
                    }
                    "BitwiseXor" => Ok(self.module.intern(1, ExprKind::RedXor(v))),
                    "BitwiseXnor" => {
                        let r = self.module.intern(1, ExprKind::RedXor(v));
                        Ok(self.module.not(r))
                    }
                    other => bail!("unsupported unary operator '{other}'"),
                }
            }
            Expr::Binary {
                op,
                width,
                signed,
                left,
                right,
            } => {
                let l = self.lower_expr(left, env)?;
                let r = self.lower_expr(right, env)?;
                let l_signed = left.is_signed();
                let r_signed = right.is_signed();
                let both_signed = l_signed && r_signed;
                match op.as_str() {
                    "LogicalAnd" => Ok(self.module.logic_and(l, r)),
                    "LogicalOr" => Ok(self.module.logic_or(l, r)),
                    "LogicalImplication" => {
                        let nl = self.module.logic_not(l);
                        Ok(self.module.logic_or(nl, r))
                    }
                    "LogicalEquivalence" => {
                        let lb = self.module.to_bool(l);
                        let rb = self.module.to_bool(r);
                        Ok(self.module.intern(1, ExprKind::Eq(lb, rb)))
                    }
                    "Equality" | "CaseEquality" => Ok(self.module.eq(l, r, both_signed)),
                    "Inequality" | "CaseInequality" => {
                        let eq = self.module.eq(l, r, both_signed);
                        Ok(self.module.not(eq))
                    }
                    "WildcardEquality" | "WildcardInequality" => {
                        let eq = if let Some((bits, mask)) = extract_wildcard_const(right, true) {
                            let w = self.module.width(l).max(bits.width);
                            let lw = self.module.resize(l, w, both_signed);
                            let val_c = self.module.c_bits(bits.resize_zext(w));
                            let mask_c = self.module.c_bits(resize_mask_ones(mask, w));
                            let masked_l = self.module.intern(w, ExprKind::And(lw, mask_c));
                            let masked_v = self.module.intern(w, ExprKind::And(val_c, mask_c));
                            self.module.intern(1, ExprKind::Eq(masked_l, masked_v))
                        } else {
                            self.module.eq(l, r, both_signed)
                        };
                        if op == "WildcardInequality" {
                            Ok(self.module.not(eq))
                        } else {
                            Ok(eq)
                        }
                    }
                    "LessThan" | "LessThanEqual" | "GreaterThan" | "GreaterThanEqual" => {
                        let w = self.module.width(l).max(self.module.width(r));
                        let l = self.module.resize(l, w, both_signed);
                        let r = self.module.resize(r, w, both_signed);
                        let kind = match (op.as_str(), both_signed) {
                            ("LessThan", false) => ExprKind::Ult(l, r),
                            ("LessThan", true) => ExprKind::Slt(l, r),
                            ("LessThanEqual", false) => ExprKind::Ule(l, r),
                            ("LessThanEqual", true) => ExprKind::Sle(l, r),
                            ("GreaterThan", false) => ExprKind::Ult(r, l),
                            ("GreaterThan", true) => ExprKind::Slt(r, l),
                            ("GreaterThanEqual", false) => ExprKind::Ule(r, l),
                            ("GreaterThanEqual", true) => ExprKind::Sle(r, l),
                            _ => unreachable!(),
                        };
                        Ok(self.module.intern(1, kind))
                    }
                    "Add" | "Subtract" | "Multiply" | "Divide" | "Mod" | "BinaryAnd"
                    | "BinaryOr" | "BinaryXor" | "BinaryXnor" => {
                        let l = self.module.resize(l, *width, both_signed);
                        let r = self.module.resize(r, *width, both_signed);
                        if self.inst.div_zero_checks && matches!(op.as_str(), "Divide" | "Mod") {
                            let zero = self.module.c_u64(*width, 0);
                            let nonzero = self.module.intern(1, ExprKind::Ne(r, zero));
                            let idx = self.prop_counter;
                            self.prop_counter += 1;
                            let guard = self.cur_guard;
                            self.add_named_property(
                                PropertyKind::Assert,
                                format!("autocheck_div_by_zero_{idx}"),
                                nonzero,
                                guard,
                                "",
                            );
                        }
                        if self.inst.overflow_checks && matches!(op.as_str(), "Add" | "Subtract") {
                            if !*signed {
                                let ew = *width + 1;
                                let le = self.module.resize(l, ew, false);
                                let re = self.module.resize(r, ew, false);
                                let ext_op = if op == "Add" {
                                    self.module.intern(ew, ExprKind::Add(le, re))
                                } else {
                                    self.module.intern(ew, ExprKind::Sub(le, re))
                                };
                                let carry = self.module.slice(ext_op, *width, *width);
                                let no_ovf = self.module.logic_not(carry);
                                let idx = self.prop_counter;
                                self.prop_counter += 1;
                                let guard = self.cur_guard;
                                self.add_named_property(
                                    PropertyKind::Assert,
                                    format!("autocheck_{}_overflow_{idx}", op.to_ascii_lowercase()),
                                    no_ovf,
                                    guard,
                                    "",
                                );
                            } else if *width >= 2 {
                                let res_s = if op == "Add" {
                                    self.module.intern(*width, ExprKind::Add(l, r))
                                } else {
                                    self.module.intern(*width, ExprKind::Sub(l, r))
                                };
                                let msb = *width - 1;
                                let l_msb = self.module.slice(l, msb, msb);
                                let r_msb = self.module.slice(r, msb, msb);
                                let res_msb = self.module.slice(res_s, msb, msb);
                                let sign_cond = if op == "Add" {
                                    self.module.intern(1, ExprKind::Eq(l_msb, r_msb))
                                } else {
                                    self.module.intern(1, ExprKind::Ne(l_msb, r_msb))
                                };
                                let flipped = self.module.intern(1, ExprKind::Ne(res_msb, l_msb));
                                let ovf = self.module.logic_and(sign_cond, flipped);
                                let no_ovf = self.module.logic_not(ovf);
                                let idx = self.prop_counter;
                                self.prop_counter += 1;
                                let guard = self.cur_guard;
                                self.add_named_property(
                                    PropertyKind::Assert,
                                    format!("autocheck_s{}_overflow_{idx}", op.to_ascii_lowercase()),
                                    no_ovf,
                                    guard,
                                    "",
                                );
                            }
                        }
                        if self.inst.overflow_checks && op == "Multiply" && *width >= 2 && *width <= 64 {
                            let ew = *width * 2;
                            let le = self.module.resize(l, ew, *signed);
                            let re = self.module.resize(r, ew, *signed);
                            let prod = self.module.intern(ew, ExprKind::Mul(le, re));
                            let upper = self.module.slice(prod, ew - 1, *width);
                            let zeros = self.module.c_u64(*width, 0);
                            let no_ovf = if *signed {
                                let ones = self
                                    .module
                                    .c_bits(ConstBits::new(*width, "1".repeat(*width as usize)));
                                let sign_bit = self.module.slice(prod, *width - 1, *width - 1);
                                let u_zero = self.module.intern(1, ExprKind::Eq(upper, zeros));
                                let u_ones = self.module.intern(1, ExprKind::Eq(upper, ones));
                                self.module.mux(sign_bit, u_ones, u_zero)
                            } else {
                                self.module.intern(1, ExprKind::Eq(upper, zeros))
                            };
                            let idx = self.prop_counter;
                            self.prop_counter += 1;
                            let guard = self.cur_guard;
                            let tag = if *signed { "smul" } else { "mul" };
                            self.add_named_property(
                                PropertyKind::Assert,
                                format!("autocheck_{tag}_overflow_{idx}"),
                                no_ovf,
                                guard,
                                "",
                            );
                        }
                        let res = match op.as_str() {
                            "Add" => self.module.intern(*width, ExprKind::Add(l, r)),
                            "Subtract" => self.module.intern(*width, ExprKind::Sub(l, r)),
                            "Multiply" => self.module.intern(*width, ExprKind::Mul(l, r)),
                            "Divide" => self.module.intern(
                                *width,
                                if *signed {
                                    ExprKind::SDiv(l, r)
                                } else {
                                    ExprKind::UDiv(l, r)
                                },
                            ),
                            "Mod" => self.module.intern(
                                *width,
                                if *signed {
                                    ExprKind::SMod(l, r)
                                } else {
                                    ExprKind::UMod(l, r)
                                },
                            ),
                            "BinaryAnd" => self.module.intern(*width, ExprKind::And(l, r)),
                            "BinaryOr" => self.module.intern(*width, ExprKind::Or(l, r)),
                            "BinaryXor" => self.module.intern(*width, ExprKind::Xor(l, r)),
                            "BinaryXnor" => {
                                let x = self.module.intern(*width, ExprKind::Xor(l, r));
                                self.module.not(x)
                            }
                            _ => unreachable!(),
                        };
                        Ok(res)
                    }
                    "LogicalShiftLeft" | "ArithmeticShiftLeft" | "LogicalShiftRight"
                    | "ArithmeticShiftRight" => {
                        if self.inst.shift_overflow_checks {
                            let trivial_const = match &self.module.expr(r).kind {
                                ExprKind::Const(c) => c.to_u64().is_some_and(|v| v < (*width as u64)),
                                _ => false,
                            };
                            if !trivial_const {
                                let rw = self.module.width(r);
                                let needed = ((*width as u64).max(1).ilog2() + 2).max(2);
                                let cmp_w = rw.max(needed);
                                let re = self.module.resize(r, cmp_w, false);
                                let limit = self.module.c_u64(cmp_w, *width as u64);
                                let ok = self.module.intern(1, ExprKind::Ult(re, limit));
                                let idx = self.prop_counter;
                                self.prop_counter += 1;
                                let guard = self.cur_guard;
                                self.add_named_property(
                                    PropertyKind::Assert,
                                    format!("autocheck_shift_overflow_{idx}"),
                                    ok,
                                    guard,
                                    "",
                                );
                            }
                        }
                        let l = self.module.resize(l, *width, l_signed);
                        let orig_rw = self.module.width(r);
                        let is_ashr = op.as_str() == "ArithmeticShiftRight" && (*signed || l_signed);
                        let r_resized = self.module.resize(r, *width, false);
                        let kind = match op.as_str() {
                            "LogicalShiftLeft" | "ArithmeticShiftLeft" => ExprKind::Shl(l, r_resized),
                            "LogicalShiftRight" => ExprKind::Lshr(l, r_resized),
                            "ArithmeticShiftRight" => {
                                if is_ashr {
                                    ExprKind::Ashr(l, r_resized)
                                } else {
                                    ExprKind::Lshr(l, r_resized)
                                }
                            }
                            _ => unreachable!(),
                        };
                        let shifted = self.module.intern(*width, kind);
                        // Guard against truncating a wider shift amount (`width(r) > width(lhs)`):
                        // e.g. `4'b1010 << 8'd16` must evaluate to 0 (or sign-fill for Ashr), not `<< 0`!
                        if orig_rw > *width {
                            let max_sh = self.module.c_u64(orig_rw, *width as u64);
                            let in_range = self.module.intern(1, ExprKind::Ult(r, max_sh));
                            let fill = if is_ashr {
                                let msb = self.module.slice(l, width.saturating_sub(1), width.saturating_sub(1));
                                self.module.resize(msb, *width, true)
                            } else {
                                self.module.c_u64(*width, 0)
                            };
                            Ok(self.module.mux(in_range, shifted, fill))
                        } else {
                            Ok(shifted)
                        }
                    }
                    "Power" => {
                        let w = (*width).max(1);
                        let l_const = match &self.module.expr(l).kind {
                            ExprKind::Const(c) => c.to_u64(),
                            _ => None,
                        };
                        let r_const = match &self.module.expr(r).kind {
                            ExprKind::Const(c) => c.to_u64(),
                            _ => None,
                        };
                        if let (Some(base), Some(exp)) = (l_const, r_const) {
                            let val = if exp == 0 {
                                1u64
                            } else if exp >= 64 {
                                if base == 0 {
                                    0
                                } else if base == 1 {
                                    1
                                } else {
                                    base.wrapping_pow(exp as u32)
                                }
                            } else {
                                base.wrapping_pow(exp as u32)
                            };
                            Ok(self.module.c_u64(w, val))
                        } else if l_const == Some(2) {
                            let one = self.module.c_u64(w, 1);
                            let sh = self.module.resize(r, w, false);
                            Ok(self.module.intern(w, ExprKind::Shl(one, sh)))
                        } else if let Some(base) =
                            l_const.filter(|&b| b > 0 && b.is_power_of_two())
                        {
                            let k = base.trailing_zeros() as u64;
                            let one = self.module.c_u64(w, 1);
                            let sh = self.module.resize(r, w, false);
                            let kc = self.module.c_u64(w, k);
                            let mul_sh = self.module.intern(w, ExprKind::Mul(sh, kc));
                            Ok(self.module.intern(w, ExprKind::Shl(one, mul_sh)))
                        } else if let Some(exp) = r_const.filter(|&e| e <= 64) {
                            let mut acc = self.module.c_u64(w, 1);
                            let mut base_e = self.module.resize(l, w, *signed || l_signed);
                            let mut e = exp;
                            while e > 0 {
                                if (e & 1) != 0 {
                                    acc = self.module.intern(w, ExprKind::Mul(acc, base_e));
                                }
                                e >>= 1;
                                if e > 0 {
                                    base_e = self.module.intern(w, ExprKind::Mul(base_e, base_e));
                                }
                            }
                            Ok(acc)
                        } else {
                            bail!("unsupported non-constant Power (**) expression")
                        }
                    }
                    other => bail!("unsupported binary operator '{other}'"),
                }
            }
            Expr::Ternary {
                width,
                cond,
                then,
                else_expr,
                ..
            } => {
                let c = self.lower_expr(cond, env)?;
                let c_b = self.module.to_bool(c);
                if let ExprKind::Const(cb) = &self.module.expr(c_b).kind {
                    if let Some(v) = cb.to_u64() {
                        if v != 0 {
                            let t = self.lower_expr(then, env)?;
                            return Ok(self.module.resize(t, *width, then.is_signed()));
                        } else {
                            let e = self.lower_expr(else_expr, env)?;
                            return Ok(self.module.resize(e, *width, else_expr.is_signed()));
                        }
                    }
                }
                let not_c = self.module.logic_not(c_b);
                let saved_g = self.cur_guard;
                self.cur_guard = self.module.logic_and(saved_g, c_b);
                let t = self.lower_expr(then, env)?;
                self.cur_guard = self.module.logic_and(saved_g, not_c);
                let e = self.lower_expr(else_expr, env)?;
                self.cur_guard = saved_g;
                let both_signed = then.is_signed() && else_expr.is_signed();
                let t = self.module.resize(t, *width, both_signed);
                let e = self.module.resize(e, *width, both_signed);
                Ok(self.module.mux(c, t, e))
            }
            Expr::Concat {
                width, operands, ..
            } => {
                fn is_zero_width_concat_item(e: &Expr) -> bool {
                    match e {
                        Expr::Replicate { count, concat, .. } => {
                            *count == 0 || is_zero_width_concat_item(concat)
                        }
                        Expr::Concat { operands, .. } => {
                            operands.iter().all(is_zero_width_concat_item)
                        }
                        _ => e.width() == 0,
                    }
                }
                let mut parts = Vec::with_capacity(operands.len());
                for op in operands {
                    if is_zero_width_concat_item(op) {
                        continue;
                    }
                    parts.push(self.lower_expr(op, env)?);
                }
                if parts.is_empty() {
                    Ok(self.module.c_u64((*width).max(1), 0))
                } else {
                    Ok(self.module.concat(parts))
                }
            }
            Expr::Replicate {
                width,
                count,
                concat,
                ..
            } => {
                if *count == 0 || concat.width() == 0 {
                    Ok(self.module.c_u64((*width).max(1), 0))
                } else {
                    let inner = self.lower_expr(concat, env)?;
                    let parts = vec![inner; *count as usize];
                    Ok(self.module.concat(parts))
                }
            }
            Expr::FieldSelect {
                width,
                bit_offset,
                value,
                ..
            } => {
                let base = self.lower_expr(value, env)?;
                let base_w = self.module.width(base);
                let lo = (*bit_offset).max(0) as u32;
                let fw = (*width).max(1);
                let hi = lo.saturating_add(fw - 1);
                Ok(safe_slice(&mut self.module, base, base_w, hi, lo))
            }
            Expr::BitSelect {
                width,
                value,
                selector,
                range_left,
                range_right,
                ..
            } => {
                let base = self.lower_expr(value, env)?;
                let elem_w = (*width).max(1);
                if let Some(idx) =
                    self.try_eval_const(selector, 32, true).and_then(|c| c.to_u64())
                {
                    let elem_idx =
                        self.normalize_bit_index(idx as i64, *range_left, *range_right);
                    let lo = elem_idx * elem_w;
                    let hi = lo + elem_w - 1;
                    let base_w = self.module.width(base);
                    if lo >= base_w {
                        Ok(self.module.c_u64(elem_w, 0))
                    } else if hi >= base_w {
                        let ext = self.module.resize(base, hi + 1, false);
                        Ok(self.module.slice(ext, hi, lo))
                    } else {
                        Ok(self.module.slice(base, hi, lo))
                    }
                } else {
                    let w = self.module.width(base);
                    let num_elems = (w / elem_w).max(1);
                    let sel = self.lower_expr(selector, env)?;
                    if self.inst.oob_bitselect_checks {
                        let guard = self.cur_guard;
                        self.emit_bitselect_oob_check(
                            "read",
                            sel,
                            selector.is_signed(),
                            num_elems,
                            *range_left,
                            *range_right,
                            guard,
                        );
                    }
                    let sel_w = self.module.resize(sel, w, false);
                    let bit_shift = if elem_w == 1 {
                        sel_w
                    } else {
                        let ew_c = self.module.c_u64(w, elem_w as u64);
                        self.module.intern(w, ExprKind::Mul(sel_w, ew_c))
                    };
                    let shifted = self.module.intern(w, ExprKind::Lshr(base, bit_shift));
                    Ok(self.module.slice(shifted, elem_w - 1, 0))
                }
            }
            Expr::Inside { left, ranges, .. } => {
                let lv = self.lower_expr(left, env)?;
                let l_signed = left.is_signed();
                let mut acc = self.module.c_bool(false);
                for item in ranges {
                    let m = self.lower_case_match("inside", lv, l_signed, item, env)?;
                    acc = self.module.logic_or(acc, m);
                }
                Ok(acc)
            }
            Expr::ValueRange { left, .. } => self.lower_expr(left, env),
            Expr::Streaming {
                width,
                slice_size,
                operands,
                ..
            } => {
                let mut parts = Vec::with_capacity(operands.len());
                for op in operands {
                    parts.push(self.lower_expr(op, env)?);
                }
                let packed = if parts.is_empty() {
                    self.module.c_u64((*width).max(1), 0)
                } else {
                    self.module.concat(parts)
                };
                let total_w = self.module.width(packed);
                let res = if *slice_size == 0 {
                    // `{>>{...}}`: left-to-right bitstream packing.
                    packed
                } else {
                    // `{<<slice_size{...}}`: reverse chunks of `slice_size` bits.
                    let chunk = (*slice_size as u32).max(1);
                    let mut chunks = Vec::new();
                    let mut hi = total_w;
                    while hi > 0 {
                        let take = chunk.min(hi);
                        let lo = hi - take;
                        chunks.push(self.module.slice(packed, hi - 1, lo));
                        hi = lo;
                    }
                    chunks.reverse();
                    self.module.concat(chunks)
                };
                Ok(self.module.resize(res, (*width).max(1), false))
            }
            Expr::MemSelect {
                width,
                signed,
                value,
                selector,
                ..
            } => {
                // Support 1D/2D/ND unpacked `localparam` constant arrays (e.g. `RhoOffset[x][y]`, `RC[rnd]`).
                fn resolve_const_array<'a>(
                    lowerer: &Lowerer,
                    expr: &'a Expr,
                ) -> Option<&'a Expr> {
                    match expr {
                        Expr::ConstArray { .. } => Some(expr),
                        Expr::MemSelect { value, selector, .. } => {
                            let parent = resolve_const_array(lowerer, value)?;
                            if let Expr::ConstArray {
                                range_left,
                                range_right,
                                elems,
                                ..
                            } = parent
                            {
                                let idx = lowerer.try_eval_i64(selector)?;
                                let pos = if *range_left <= *range_right {
                                    usize::try_from(idx - *range_left).ok()?
                                } else {
                                    usize::try_from(*range_left - idx).ok()?
                                };
                                elems.get(pos)
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                }
                if let Some(elem_expr) = resolve_const_array(self, expr) {
                    return self.lower_expr(elem_expr, env);
                }
                if let Some(Expr::ConstArray {
                    range_left,
                    range_right,
                    elems,
                    ..
                }) = resolve_const_array(self, value)
                {
                    let sel_e = self.lower_expr(selector, env)?;
                    let sel_w = self.module.width(sel_e);
                    let w = (*width).max(1);
                    let mut cur = self.module.c_u64(w, 0);
                    for (i, elem) in elems.iter().enumerate() {
                        let ev = self.lower_expr(elem, env)?;
                        let ev = self.module.resize(ev, w, *signed);
                        let raw_idx = if *range_left <= *range_right {
                            *range_left + i as i64
                        } else {
                            *range_left - i as i64
                        };
                        let c_idx = self.module.c_u64(sel_w, raw_idx as u64);
                        let hit = self.module.eq(sel_e, c_idx, false);
                        cur = self.module.mux(hit, ev, cur);
                    }
                    return Ok(cur);
                }
                if let Expr::Ref { name, .. } = value.as_ref() {
                    if let Some(&mem_id) = self.module.mem_by_name.get(name) {
                        if let Some(elems) = self.comb_mem_elems.get(&mem_id).cloned() {
                            let lo = *self.mem_lo.get(&mem_id).unwrap_or(&0) as i64;
                            if let Some(raw_idx) = self.try_eval_i64(selector) {
                                if let Ok(idx) = usize::try_from(raw_idx - lo) {
                                    if let Some(&sig) = elems.get(idx) {
                                        return Ok(self.module.sig_expr(sig));
                                    }
                                }
                            }
                            let dw = self.module.memory(mem_id).data_width;
                            let sel_e = self.lower_expr(selector, env)?;
                            let sel_w = self.module.width(sel_e);
                            let mut cur = self.module.c_u64(dw, 0);
                            for (i, &sig) in elems.iter().enumerate() {
                                let c_idx = self.module.c_u64(sel_w, (lo + i as i64) as u64);
                                let hit = self.module.eq(sel_e, c_idx, false);
                                let ev = self.module.sig_expr(sig);
                                cur = self.module.mux(hit, ev, cur);
                            }
                            return Ok(cur);
                        }
                        let mem = self.module.memory(mem_id);
                        let aw = mem.addr_width;
                        let dw = mem.data_width;
                        let depth = mem.depth;
                        let mem_name = mem.name.clone();
                        let addr_raw = self.lower_expr(selector, env)?;
                        let addr_norm = self.normalize_mem_addr(mem_id, addr_raw, aw);
                        if self.inst.oob_memory_checks {
                            let rw = self.module.width(addr_norm).max(aw + 1);
                            let addr_ext = self.module.resize(addr_norm, rw, false);
                            let depth_c = self.module.c_u64(rw, depth as u64);
                            let in_bounds = self.module.intern(1, ExprKind::Ult(addr_ext, depth_c));
                            let idx = self.prop_counter;
                            self.prop_counter += 1;
                            let guard = self.cur_guard;
                            self.add_named_property(
                                PropertyKind::Assert,
                                format!("autocheck_oob_mem_read_{mem_name}_{idx}"),
                                in_bounds,
                                guard,
                                "",
                            );
                        }
                        let addr = self.module.resize(addr_norm, aw, false);
                        return Ok(self
                            .module
                            .intern(dw, ExprKind::MemRead { mem: mem_id, addr }));
                    } else if self.local_exprs.contains_key(name) {
                        let w = (*width).max(1);
                        if let Some(idx) = self.try_eval_i64(selector) {
                            let elem_key = format!("{name}$elem${idx}");
                            let val = self
                                .local_exprs
                                .get(&elem_key)
                                .copied()
                                .unwrap_or_else(|| self.module.c_u64(w, 0));
                            return Ok(self.module.resize(val, w, *signed));
                        }
                        let prefix = format!("{name}$elem$");
                        let sel_e = self.lower_expr(selector, env)?;
                        let sel_w = self.module.width(sel_e);
                        let mut elems: Vec<(i64, ExprId)> = self
                            .local_exprs
                            .iter()
                            .filter_map(|(k, &v)| {
                                k.strip_prefix(&prefix)
                                    .and_then(|s| s.parse::<i64>().ok())
                                    .map(|idx| (idx, v))
                            })
                            .collect();
                        elems.sort_by_key(|(idx, _)| *idx);
                        let mut cur = self.module.c_u64(w, 0);
                        for (idx, val) in elems {
                            let c_idx = self.module.c_u64(sel_w, idx as u64);
                            let hit = self.module.eq(sel_e, c_idx, false);
                            let val_w = self.module.resize(val, w, *signed);
                            cur = self.module.mux(hit, val_w, cur);
                        }
                        return Ok(cur);
                    }
                }
                bail!("unknown memory in MemSelect")
            }
            Expr::RangeSelect {
                width,
                value,
                sel_kind,
                left_const,
                right_const,
                left,
                right,
                range_left,
                range_right,
                ..
            } => {
                let base = self.lower_expr(value, env)?;
                let base_w = self.module.width(base);
                let eff_left_const = left_const
                    .or_else(|| left.as_ref().and_then(|e| self.try_eval_i64(e)));
                let eff_right_const = right_const
                    .or_else(|| right.as_ref().and_then(|e| self.try_eval_i64(e)));
                match (sel_kind.as_str(), eff_left_const, eff_right_const) {
                    ("simple", Some(l), Some(r)) => {
                        let hi = self.normalize_bit_index(l, *range_left, *range_right);
                        let lo = self.normalize_bit_index(r, *range_left, *range_right);
                        let (hi, lo) = if hi >= lo { (hi, lo) } else { (lo, hi) };
                        Ok(safe_slice(&mut self.module, base, base_w, hi, lo))
                    }
                    ("indexed_up", Some(base_idx), _) => {
                        let lo = self.normalize_bit_index(base_idx, *range_left, *range_right);
                        let slice_w = eff_right_const
                            .map(|w| w as u32)
                            .unwrap_or((*width).max(1))
                            .max(1);
                        let hi = lo + slice_w - 1;
                        Ok(safe_slice(&mut self.module, base, base_w, hi, lo))
                    }
                    ("indexed_down", Some(base_idx), _) => {
                        let hi = self.normalize_bit_index(base_idx, *range_left, *range_right);
                        let slice_w = eff_right_const
                            .map(|w| w as u32)
                            .unwrap_or((*width).max(1))
                            .max(1);
                        let lo = hi.saturating_add(1).saturating_sub(slice_w);
                        Ok(safe_slice(&mut self.module, base, base_w, hi, lo))
                    }
                    ("indexed_up", None, _) => {
                        let w = self.module.width(base);
                        let slice_w = (*width).max(1);
                        let left_e = left
                            .as_deref()
                            .ok_or_else(|| anyhow!("missing dynamic indexed_up base expression"))?;
                        let shift_raw = self.lower_expr(left_e, env)?;
                        if self.inst.oob_bitselect_checks {
                            let sw = self.module.width(shift_raw);
                            let cmp_w = sw.max(((w as u64).max(1).ilog2() + 3).max(4));
                            let se = self.module.resize(shift_raw, cmp_w, false);
                            let slice_wc = self.module.c_u64(cmp_w, slice_w as u64);
                            let end = self.module.intern(cmp_w, ExprKind::Add(se, slice_wc));
                            let limit = self.module.c_u64(cmp_w, w as u64);
                            let in_bounds = self.module.intern(1, ExprKind::Ule(end, limit));
                            let idx = self.prop_counter;
                            self.prop_counter += 1;
                            let guard = self.cur_guard;
                            self.add_named_property(
                                PropertyKind::Assert,
                                format!("autocheck_oob_bitselect_part_{idx}"),
                                in_bounds,
                                guard,
                                "",
                            );
                        }
                        let shift = self.module.resize(shift_raw, w, false);
                        let shifted = self.module.intern(w, ExprKind::Lshr(base, shift));
                        Ok(safe_slice(&mut self.module, shifted, w, slice_w - 1, 0))
                    }
                    ("indexed_down", None, _) => {
                        let w = self.module.width(base);
                        let slice_w = (*width).max(1);
                        let left_e = left
                            .as_deref()
                            .ok_or_else(|| anyhow!("missing dynamic indexed_down base expression"))?;
                        let hi_raw = self.lower_expr(left_e, env)?;
                        if self.inst.oob_bitselect_checks {
                            let sw = self.module.width(hi_raw);
                            let cmp_w = sw.max(((w as u64).max(1).ilog2() + 3).max(4));
                            let he = self.module.resize(hi_raw, cmp_w, false);
                            let min_hi = self.module.c_u64(cmp_w, (slice_w - 1) as u64);
                            let max_hi = self.module.c_u64(cmp_w, (w - 1) as u64);
                            let ge_min = self.module.intern(1, ExprKind::Ule(min_hi, he));
                            let le_max = self.module.intern(1, ExprKind::Ule(he, max_hi));
                            let in_bounds = self.module.logic_and(ge_min, le_max);
                            let idx = self.prop_counter;
                            self.prop_counter += 1;
                            let guard = self.cur_guard;
                            self.add_named_property(
                                PropertyKind::Assert,
                                format!("autocheck_oob_bitselect_part_{idx}"),
                                in_bounds,
                                guard,
                                "",
                            );
                        }
                        let hi_w = self.module.resize(hi_raw, w, false);
                        let sub_amt = self.module.c_u64(w, (slice_w - 1) as u64);
                        let shift = self.module.intern(w, ExprKind::Sub(hi_w, sub_amt));
                        let shifted = self.module.intern(w, ExprKind::Lshr(base, shift));
                        Ok(safe_slice(&mut self.module, shifted, w, slice_w - 1, 0))
                    }
                    _ => bail!("unsupported dynamic range select"),
                }
            }
            Expr::FuncCall {
                name,
                width,
                signed,
                params,
                args,
                body,
            } => {
                // Inline pure combinational SystemVerilog function call.
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    arg_vals.push(self.lower_expr(a, env)?);
                }
                let saved_locals = std::mem::take(&mut self.local_exprs);
                let saved_const_locals = std::mem::take(&mut self.const_locals);
                for (p, v) in params.iter().zip(arg_vals) {
                    self.local_exprs.insert(p.clone(), v);
                }
                let ret_w = (*width).max(1);
                let zero = self.module.c_u64(ret_w, 0);
                self.local_exprs.insert(name.clone(), zero);
                self.local_exprs.insert("$return".to_string(), zero);
                self.local_exprs
                    .insert("$returned".to_string(), self.module.c_bool(false));

                let mut fn_env = env.clone();
                let mut fn_nba = HashMap::new();
                let mut fn_mw = Vec::new();
                let en = self.module.c_bool(true);
                let body_res =
                    self.lower_stmt(body, en, &mut fn_env, &mut fn_nba, &mut fn_mw, false, None);
                if let Err(e) = body_res {
                    self.local_exprs = saved_locals;
                    self.const_locals = saved_const_locals;
                    return Err(e);
                }

                let returned_flag = self
                    .local_exprs
                    .get("$returned")
                    .copied()
                    .unwrap_or_else(|| self.module.c_bool(false));
                let ret_stmt_val = self
                    .local_exprs
                    .get("$return")
                    .copied()
                    .unwrap_or(zero);
                let ret_var_val = self
                    .local_exprs
                    .get(name)
                    .copied()
                    .unwrap_or(zero);
                let r_stmt = self.module.resize(ret_stmt_val, ret_w, *signed);
                let r_var = self.module.resize(ret_var_val, ret_w, *signed);
                let ret = self.module.mux(returned_flag, r_stmt, r_var);
                self.local_exprs = saved_locals;
                self.const_locals = saved_const_locals;
                Ok(ret)
            }
            Expr::Call {
                name,
                width,
                signed,
                args,
            } => self.lower_system_call(name, *width, *signed, args, env),
            Expr::AssignExpr { rhs, .. } => self.lower_expr(rhs, env),
            Expr::ConstArray { width, .. } => Ok(self.module.c_u64((*width).max(1), 0)),
            Expr::Unsupported { .. } => bail!("unsupported SystemVerilog expression"),
        }
    }

    fn lower_system_call(
        &mut self,
        name: &str,
        width: u32,
        signed: bool,
        args: &[Expr],
        env: &HashMap<SignalId, ExprId>,
    ) -> Result<ExprId> {
        match name {
            "$initstate" => Ok(self.get_or_create_initstate()),
            "$anyseq" | "$allseq" => {
                let sname = format!("$anyseq_{}", self.any_counter);
                self.any_counter += 1;
                let sig = self
                    .module
                    .add_signal(sname, width, signed, SignalKind::AnySeq);
                Ok(self.module.sig_expr(sig))
            }
            "$anyconst" | "$allconst" => {
                let sname = format!("$anyconst_{}", self.any_counter);
                self.any_counter += 1;
                let sig = self
                    .module
                    .add_signal(sname, width, signed, SignalKind::AnyConst);
                Ok(self.module.sig_expr(sig))
            }
            "$past" => {
                if args.is_empty() {
                    bail!("$past requires at least 1 argument");
                }
                let ticks = if args.len() >= 2 {
                    self.try_eval_const(&args[1], 32, false)
                        .and_then(|c| c.to_u64())
                        .unwrap_or(1) as usize
                } else {
                    1
                };
                let mut val = self.lower_expr(&args[0], env)?;
                for _ in 0..ticks {
                    val = self.make_past_reg(val, None);
                }
                Ok(self.module.resize(val, width, signed))
            }
            "$rose" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$rose requires 1 argument"))?;
                let cur = self.lower_expr(arg0, env)?;
                let cur_bit = self.module.slice(cur, 0, 0);
                let prev = self.make_past_reg(cur_bit, None);
                let not_prev = self.module.not(prev);
                Ok(self.module.intern(1, ExprKind::And(not_prev, cur_bit)))
            }
            "$fell" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$fell requires 1 argument"))?;
                let cur = self.lower_expr(arg0, env)?;
                let cur_bit = self.module.slice(cur, 0, 0);
                let prev = self.make_past_reg(cur_bit, None);
                let not_cur = self.module.not(cur_bit);
                Ok(self.module.intern(1, ExprKind::And(prev, not_cur)))
            }
            "$stable" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$stable requires 1 argument"))?;
                let cur = self.lower_expr(arg0, env)?;
                let prev = self.make_past_reg(cur, None);
                Ok(self.module.eq(cur, prev, false))
            }
            "$changed" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$changed requires 1 argument"))?;
                let cur = self.lower_expr(arg0, env)?;
                let prev = self.make_past_reg(cur, None);
                let eq = self.module.eq(cur, prev, false);
                Ok(self.module.not(eq))
            }
            "$signed" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$signed requires 1 argument"))?;
                let v = self.lower_expr(arg0, env)?;
                Ok(self.module.resize(v, width, true))
            }
            "$unsigned" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$unsigned requires 1 argument"))?;
                let v = self.lower_expr(arg0, env)?;
                Ok(self.module.resize(v, width, false))
            }
            "$onehot" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$onehot requires 1 argument"))?;
                let v = self.lower_expr(arg0, env)?;
                let w = self.module.width(v);
                let zero = self.module.c_u64(w, 0);
                let one = self.module.c_u64(w, 1);
                let nonzero = self.module.intern(1, ExprKind::Ne(v, zero));
                let minus1 = self.module.intern(w, ExprKind::Sub(v, one));
                let masked = self.module.intern(w, ExprKind::And(v, minus1));
                let single = self.module.intern(1, ExprKind::Eq(masked, zero));
                Ok(self.module.intern(1, ExprKind::And(nonzero, single)))
            }
            "$onehot0" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$onehot0 requires 1 argument"))?;
                let v = self.lower_expr(arg0, env)?;
                let w = self.module.width(v);
                let zero = self.module.c_u64(w, 0);
                let one = self.module.c_u64(w, 1);
                let minus1 = self.module.intern(w, ExprKind::Sub(v, one));
                let masked = self.module.intern(w, ExprKind::And(v, minus1));
                Ok(self.module.intern(1, ExprKind::Eq(masked, zero)))
            }
            "$countones" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$countones requires 1 argument"))?;
                let v = self.lower_expr(arg0, env)?;
                let vw = self.module.width(v);
                // Balanced binary minimum-width popcount tree (O(log w) depth instead of O(w) 32-bit adders).
                let mut level: Vec<ExprId> = (0..vw).map(|bit| self.module.slice(v, bit, bit)).collect();
                let mut cur_w = 1u32;
                while level.len() > 1 {
                    let next_w = (cur_w + 1).min(width);
                    let mut next = Vec::with_capacity(level.len().div_ceil(2));
                    let mut it = level.into_iter();
                    while let Some(a) = it.next() {
                        if let Some(b) = it.next() {
                            let az = self.module.resize(a, next_w, false);
                            let bz = self.module.resize(b, next_w, false);
                            next.push(self.module.intern(next_w, ExprKind::Add(az, bz)));
                        } else {
                            next.push(self.module.resize(a, next_w, false));
                        }
                    }
                    level = next;
                    cur_w = next_w;
                }
                let root = level
                    .pop()
                    .unwrap_or_else(|| self.module.c_u64(width, 0));
                Ok(self.module.resize(root, width, false))
            }
            "$countbits" => {
                let arg0 = args
                    .first()
                    .ok_or_else(|| anyhow!("$countbits requires at least 2 arguments"))?;
                if args.len() < 2 {
                    bail!("$countbits requires at least 2 arguments");
                }
                let v = self.lower_expr(arg0, env)?;
                let vw = self.module.width(v);
                let mut match_zero = false;
                let mut match_one = false;
                let mut dyn_controls = Vec::new();
                for ctrl in &args[1..] {
                    if let Some(val) = self.try_eval_i64(ctrl) {
                        if (val & 1) == 0 {
                            match_zero = true;
                        } else {
                            match_one = true;
                        }
                    } else {
                        let ce = self.lower_expr(ctrl, env)?;
                        dyn_controls.push(self.module.slice(ce, 0, 0));
                    }
                }
                if match_zero && match_one {
                    return Ok(self.module.c_u64(width, vw as u64));
                }
                let mut level: Vec<ExprId> = Vec::with_capacity(vw as usize);
                for bit in 0..vw {
                    let b = self.module.slice(v, bit, bit);
                    let mut hit = if match_one {
                        b
                    } else if match_zero {
                        self.module.not(b)
                    } else {
                        self.module.c_bool(false)
                    };
                    for &dc in &dyn_controls {
                        let eq_dc = self.module.eq(b, dc, false);
                        hit = self.module.logic_or(hit, eq_dc);
                    }
                    level.push(hit);
                }
                let mut cur_w = 1u32;
                while level.len() > 1 {
                    let next_w = (cur_w + 1).min(width);
                    let mut next = Vec::with_capacity(level.len().div_ceil(2));
                    let mut it = level.into_iter();
                    while let Some(a) = it.next() {
                        if let Some(b) = it.next() {
                            let az = self.module.resize(a, next_w, false);
                            let bz = self.module.resize(b, next_w, false);
                            next.push(self.module.intern(next_w, ExprKind::Add(az, bz)));
                        } else {
                            next.push(self.module.resize(a, next_w, false));
                        }
                    }
                    level = next;
                    cur_w = next_w;
                }
                let root = level
                    .pop()
                    .unwrap_or_else(|| self.module.c_u64(width, 0));
                Ok(self.module.resize(root, width, false))
            }
            "$isunknown" => {
                if let Some(arg) = args.first() {
                    let _ = self.lower_expr(arg, env)?;
                }
                Ok(self.module.c_bool(false))
            }
            "$clog2" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$clog2 requires 1 argument"))?;
                let v = self.lower_expr(arg0, env)?;
                if let ExprKind::Const(c) = &self.module.expr(v).kind {
                    if let Some(n) = c.to_u64() {
                        let res = if n <= 1 {
                            0u64
                        } else {
                            (64 - (n - 1).leading_zeros()) as u64
                        };
                        return Ok(self.module.c_u64(width, res));
                    }
                }
                // Dynamic $clog2(v): highest set bit of (v - 1) plus 1, or 0 if v <= 1.
                let vw = self.module.width(v);
                let one_v = self.module.c_u64(vw, 1);
                let vm1 = self.module.intern(vw, ExprKind::Sub(v, one_v));
                let mut acc = self.module.c_u64(width, 0);
                for bit in 0..vw {
                    let b = self.module.slice(vm1, bit, bit);
                    let c_val = self.module.c_u64(width, (bit + 1) as u64);
                    acc = self.module.mux(b, c_val, acc);
                }
                let le1 = self.module.intern(1, ExprKind::Ule(v, one_v));
                let zero = self.module.c_u64(width, 0);
                Ok(self.module.mux(le1, zero, acc))
            }
            "$bits" => {
                let arg0 = args.first().ok_or_else(|| anyhow!("$bits requires 1 argument"))?;
                let v = self.lower_expr(arg0, env)?;
                let vw = self.module.width(v);
                Ok(self.module.c_u64(width, vw as u64))
            }
            other => bail!("unsupported system function call '{other}'"),
        }
    }

    fn eval_loop_step(&self, var: &str, step: &Expr) -> Result<i64> {
        let cur = *self
            .const_locals
            .get(var)
            .ok_or_else(|| anyhow!("missing loop var '{var}'"))?;
        match step {
            Expr::AssignExpr { rhs, .. } => self
                .try_eval_i64(rhs)
                .ok_or_else(|| anyhow!("non-constant for-loop step expression")),
            Expr::Unary { op, .. } if op == "Postincrement" || op == "Preincrement" => Ok(cur + 1),
            Expr::Unary { op, .. } if op == "Postdecrement" || op == "Predecrement" => Ok(cur - 1),
            _ => self
                .try_eval_i64(step)
                .ok_or_else(|| anyhow!("unsupported for-loop step: {step:?}")),
        }
    }

    fn bits_to_i64(c: &ConstBits, signed: bool) -> Option<i64> {
        let raw = c.to_u64()?;
        if signed && c.width > 0 && c.width < 64 && ((raw >> (c.width - 1)) & 1) != 0 {
            let ext = !((1u64 << c.width) - 1);
            Some((raw | ext) as i64)
        } else {
            Some(raw as i64)
        }
    }

    fn slice_bits_lsb(parent: &str, lo: usize, fw: usize) -> Option<String> {
        let plen = parent.len();
        let mut out = String::with_capacity(fw);
        let pb = parent.as_bytes();
        for i in (0..fw).rev() {
            let bit_idx = lo + i;
            let ch = if bit_idx < plen {
                pb[plen - 1 - bit_idx] as char
            } else {
                '0'
            };
            out.push(ch);
        }
        Some(out)
    }

    fn eval_const_bits_raw(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Const { bits, .. } => {
                if bits.bytes().all(|b| b == b'0' || b == b'1') {
                    Some(bits.clone())
                } else {
                    None
                }
            }
            Expr::Ref { name, .. } => {
                let &eid = self.local_exprs.get(name)?;
                match &self.module.expr(eid).kind {
                    ExprKind::Const(c) => {
                        let bits = &c.bits;
                        if bits.bytes().all(|b| b == b'0' || b == b'1') {
                            Some(bits.clone())
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            Expr::FieldSelect {
                width,
                bit_offset,
                value,
                ..
            } => {
                let parent = self.eval_const_bits_raw(value)?;
                Self::slice_bits_lsb(&parent, *bit_offset as usize, (*width).max(1) as usize)
            }
            Expr::RangeSelect {
                sel_kind,
                left_const,
                right_const,
                left,
                right,
                range_left,
                range_right,
                value,
                ..
            } if sel_kind == "simple" => {
                let parent = self.eval_const_bits_raw(value)?;
                let l = (*left_const).or_else(|| left.as_ref().and_then(|e| self.try_eval_i64(e)))?;
                let r = (*right_const).or_else(|| right.as_ref().and_then(|e| self.try_eval_i64(e)))?;
                let hi_r = self.normalize_bit_index(l, *range_left, *range_right);
                let lo_r = self.normalize_bit_index(r, *range_left, *range_right);
                let (hi, lo) = if hi_r >= lo_r { (hi_r, lo_r) } else { (lo_r, hi_r) };
                Self::slice_bits_lsb(&parent, lo as usize, (hi - lo + 1) as usize)
            }
            Expr::Conv { width, operand, .. } => {
                let bits = self.eval_const_bits_raw(operand)?;
                let target = (*width).max(1) as usize;
                Some(if bits.len() >= target {
                    bits[bits.len() - target..].to_string()
                } else {
                    format!("{}{}", "0".repeat(target - bits.len()), bits)
                })
            }
            _ => None,
        }
    }

    fn try_eval_i64(&self, expr: &Expr) -> Option<i64> {
        match expr {
            Expr::Const { width, signed, bits, .. } => {
                let c = ConstBits::new(*width, bits.clone());
                Self::bits_to_i64(&c, *signed)
            }
            Expr::Ref { name, signed, .. } => {
                if let Some(v) = self.const_locals.get(name).copied() {
                    return Some(v);
                }
                if let Some(&eid) = self.local_exprs.get(name) {
                    if let ExprKind::Const(c) = &self.module.expr(eid).kind {
                        return Self::bits_to_i64(c, *signed);
                    }
                }
                None
            }
            Expr::FieldSelect { signed, .. } | Expr::RangeSelect { signed, .. } => {
                let bits = self.eval_const_bits_raw(expr)?;
                if bits.is_empty() {
                    return None;
                }
                let c = ConstBits::new(bits.len() as u32, bits);
                Self::bits_to_i64(&c, *signed)
            }
            Expr::Ternary {
                cond,
                then,
                else_expr,
                ..
            } => {
                let c = self.try_eval_i64(cond)?;
                if c != 0 {
                    self.try_eval_i64(then)
                } else {
                    self.try_eval_i64(else_expr)
                }
            }
            Expr::Conv { operand, .. } => self.try_eval_i64(operand),
            Expr::Unary { op, operand, .. } => {
                let v = self.try_eval_i64(operand)?;
                match op.as_str() {
                    "Plus" => Some(v),
                    "Minus" => Some(-v),
                    "LogicalNot" => Some(i64::from(v == 0)),
                    _ => None,
                }
            }
            Expr::Binary {
                op, left, right, ..
            } => {
                let l = self.try_eval_i64(left)?;
                let r = self.try_eval_i64(right)?;
                match op.as_str() {
                    "Add" => Some(l.wrapping_add(r)),
                    "Subtract" => Some(l.wrapping_sub(r)),
                    "Multiply" => Some(l.wrapping_mul(r)),
                    "Divide" if r != 0 => Some(l / r),
                    "Mod" if r != 0 => Some(l % r),
                    "Power" if r >= 0 && r < 63 => Some(l.wrapping_pow(r as u32)),
                    "BinaryAnd" => Some(l & r),
                    "BinaryOr" => Some(l | r),
                    "BinaryXor" => Some(l ^ r),
                    "LogicalShiftLeft" | "ArithmeticShiftLeft" if (0..64).contains(&r) => {
                        Some(l.wrapping_shl(r as u32))
                    }
                    "LogicalShiftRight" if (0..64).contains(&r) => {
                        Some(((l as u64).wrapping_shr(r as u32)) as i64)
                    }
                    "ArithmeticShiftRight" if (0..64).contains(&r) => {
                        Some(l.wrapping_shr(r as u32))
                    }
                    "LessThan" => Some(i64::from(l < r)),
                    "LessThanEqual" => Some(i64::from(l <= r)),
                    "GreaterThan" => Some(i64::from(l > r)),
                    "GreaterThanEqual" => Some(i64::from(l >= r)),
                    "Equality" => Some(i64::from(l == r)),
                    "Inequality" => Some(i64::from(l != r)),
                    "LogicalAnd" => Some(i64::from(l != 0 && r != 0)),
                    "LogicalOr" => Some(i64::from(l != 0 || r != 0)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn try_eval_const(&self, expr: &Expr, target_width: u32, signed: bool) -> Option<ConstBits> {
        match expr {
            Expr::Const { width, bits, .. } => {
                let c = ConstBits::new(*width, bits.clone());
                Some(if signed {
                    c.resize_sext(target_width)
                } else {
                    c.resize_zext(target_width)
                })
            }
            Expr::Ref { name, .. } => {
                if let Some(&v) = self.const_locals.get(name) {
                    return Some(ConstBits::from_i64(target_width, v));
                }
                if let Some(&eid) = self.local_exprs.get(name) {
                    if let ExprKind::Const(c) = &self.module.expr(eid).kind {
                        return Some(if signed {
                            c.resize_sext(target_width)
                        } else {
                            c.resize_zext(target_width)
                        });
                    }
                }
                None
            }
            Expr::FieldSelect { .. } | Expr::RangeSelect { .. } => {
                let bits = self.eval_const_bits_raw(expr)?;
                if bits.is_empty() {
                    return None;
                }
                let c = ConstBits::new(bits.len() as u32, bits);
                Some(if signed {
                    c.resize_sext(target_width)
                } else {
                    c.resize_zext(target_width)
                })
            }
            Expr::Ternary {
                cond,
                then,
                else_expr,
                ..
            } => {
                let c = self.try_eval_i64(cond)?;
                if c != 0 {
                    self.try_eval_const(then, target_width, signed)
                } else {
                    self.try_eval_const(else_expr, target_width, signed)
                }
            }
            Expr::Conv { operand, .. } => {
                self.try_eval_const(operand, target_width, operand.is_signed())
            }
            Expr::Unary { op, operand, .. } if op == "Minus" => {
                let c = self.try_eval_const(operand, target_width, signed)?;
                let v = c.to_u128()?;
                let mask = if target_width == 128 {
                    u128::MAX
                } else {
                    (1u128 << target_width) - 1
                };
                Some(ConstBits::from_u128(target_width, v.wrapping_neg() & mask))
            }
            Expr::Binary {
                op, left, right, ..
            } => {
                let l = self.try_eval_const(left, target_width, signed)?.to_u128()?;
                let r = self
                    .try_eval_const(right, target_width, signed)?
                    .to_u128()?;
                let mask = if target_width == 128 {
                    u128::MAX
                } else {
                    (1u128 << target_width) - 1
                };
                let val = match op.as_str() {
                    "Add" => l.wrapping_add(r),
                    "Subtract" => l.wrapping_sub(r),
                    "Multiply" => l.wrapping_mul(r),
                    "Divide" if r != 0 => l / r,
                    "Mod" if r != 0 => l % r,
                    "Power" if r < 128 => l.wrapping_pow(r as u32),
                    "BinaryAnd" => l & r,
                    "BinaryOr" => l | r,
                    "BinaryXor" => l ^ r,
                    "LogicalShiftLeft" | "ArithmeticShiftLeft" if r < 128 => l.wrapping_shl(r as u32),
                    "LogicalShiftRight" if r < 128 => l.wrapping_shr(r as u32),
                    "ArithmeticShiftRight" if r < 128 => {
                        if signed || left.is_signed() {
                            let shift = 128 - target_width.clamp(1, 128);
                            let signed_l = ((l << shift) as i128) >> shift;
                            (signed_l.wrapping_shr(r as u32)) as u128
                        } else {
                            l.wrapping_shr(r as u32)
                        }
                    }
                    _ => return None,
                };
                Some(ConstBits::from_u128(target_width, val & mask))
            }
            _ => None,
        }
    }
    fn emit_bitselect_oob_check(
        &mut self,
        dir: &str,
        sel: ExprId,
        sel_signed: bool,
        vec_width: u32,
        range_left: Option<i64>,
        range_right: Option<i64>,
        guard: ExprId,
    ) {
        let (lo_i, hi_i) = match (range_left, range_right) {
            (Some(l), Some(r)) => (l.min(r), l.max(r)),
            _ => (0i64, vec_width as i64 - 1),
        };
        let sw = self.module.width(sel);
        // Statically in-bounds unsigned selector on `[vec_width-1:0]` needs no assertion.
        if !sel_signed && lo_i == 0 && hi_i == (vec_width as i64 - 1) && sw < 64 && (1u128 << sw) <= vec_width as u128 {
            return;
        }
        let in_bounds = if !sel_signed && lo_i >= 0 {
            let max_u = hi_i as u64;
            let needed = (max_u.max(1).ilog2() + 2).max(2);
            let cmp_w = sw.max(needed);
            let se = self.module.resize(sel, cmp_w, false);
            let hi_c = self.module.c_u64(cmp_w, max_u);
            let le_hi = self.module.intern(1, ExprKind::Ule(se, hi_c));
            if lo_i == 0 {
                le_hi
            } else {
                let lo_c = self.module.c_u64(cmp_w, lo_i as u64);
                let ge_lo = self.module.intern(1, ExprKind::Ule(lo_c, se));
                self.module.logic_and(ge_lo, le_hi)
            }
        } else {
            let cmp_w = sw.max(32) + 1;
            let se = self.module.resize(sel, cmp_w, sel_signed);
            let lo_c = self.module.c_bits(ConstBits::from_i64(cmp_w, lo_i));
            let hi_c = self.module.c_bits(ConstBits::from_i64(cmp_w, hi_i));
            let ge_lo = self.module.intern(1, ExprKind::Sle(lo_c, se));
            let le_hi = self.module.intern(1, ExprKind::Sle(se, hi_c));
            self.module.logic_and(ge_lo, le_hi)
        };
        let idx = self.prop_counter;
        self.prop_counter += 1;
        self.add_named_property(
            PropertyKind::Assert,
            format!("autocheck_oob_bitselect_{dir}_{idx}"),
            in_bounds,
            guard,
            "",
        );
    }
}

/// Simplify nested `Slice(Concat(...), hi, lo)` nodes created by sequential bit-slice updates
/// (e.g. `y[0] = a; y[1] = b;`) so fully assigned vectors have no residual self-references.
fn collapse_slice_concat(module: &mut Module, expr: ExprId) -> ExprId {
    let mut cache = HashMap::new();
    let mut mux_budget: usize = 2048;
    collapse_slice_concat_inner(module, expr, &mut cache, &mut mux_budget)
}

fn collapse_slice_concat_inner(
    module: &mut Module,
    expr: ExprId,
    cache: &mut HashMap<ExprId, ExprId>,
    mux_budget: &mut usize,
) -> ExprId {
    if let Some(&r) = cache.get(&expr) {
        return r;
    }
    let node = module.expr(expr).clone();
    let res = match node.kind {
        ExprKind::Slice { expr: inner, hi, lo } => {
            let inner = collapse_slice_concat_inner(module, inner, cache, mux_budget);
            if let ExprKind::Concat(parts) = module.expr(inner).kind.clone() {
                let total_w = module.width(inner);
                let mut cur_hi = total_w;
                let mut out_parts = Vec::new();
                for p in parts {
                    let pw = module.width(p);
                    let p_lo = cur_hi - pw;
                    let p_hi = cur_hi - 1;
                    cur_hi = p_lo;
                    if hi >= p_lo && lo <= p_hi {
                        let sub_hi = hi.min(p_hi) - p_lo;
                        let sub_lo = lo.max(p_lo) - p_lo;
                        let sliced = if sub_hi == pw - 1 && sub_lo == 0 {
                            p
                        } else {
                            let s = module.slice(p, sub_hi, sub_lo);
                            collapse_slice_concat_inner(module, s, cache, mux_budget)
                        };
                        out_parts.push(sliced);
                    }
                }
                if !out_parts.is_empty() {
                    module.concat(out_parts)
                } else {
                    module.slice(inner, hi, lo)
                }
            } else if *mux_budget > 0 {
                if let ExprKind::Mux {
                    cond: c,
                    then_val: t,
                    else_val: e,
                } = module.expr(inner).kind
                {
                    *mux_budget -= 1;
                    let ts = module.slice(t, hi, lo);
                    let es = module.slice(e, hi, lo);
                    let ts = collapse_slice_concat_inner(module, ts, cache, mux_budget);
                    let es = collapse_slice_concat_inner(module, es, cache, mux_budget);
                    if ts == es {
                        ts
                    } else {
                        module.mux(c, ts, es)
                    }
                } else {
                    module.slice(inner, hi, lo)
                }
            } else {
                module.slice(inner, hi, lo)
            }
        }
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            let c = collapse_slice_concat_inner(module, cond, cache, mux_budget);
            let t = collapse_slice_concat_inner(module, then_val, cache, mux_budget);
            let e = collapse_slice_concat_inner(module, else_val, cache, mux_budget);
            module.mux(c, t, e)
        }
        ExprKind::Concat(parts) => {
            let mapped: Vec<ExprId> = parts
                .iter()
                .map(|&p| collapse_slice_concat_inner(module, p, cache, mux_budget))
                .collect();
            module.concat(mapped)
        }
        ExprKind::Not(a) => {
            let na = collapse_slice_concat_inner(module, a, cache, mux_budget);
            if na == a { expr } else { module.intern(node.width, ExprKind::Not(na)) }
        }
        ExprKind::Neg(a) => {
            let na = collapse_slice_concat_inner(module, a, cache, mux_budget);
            if na == a { expr } else { module.intern(node.width, ExprKind::Neg(na)) }
        }
        ExprKind::RedAnd(a) => {
            let na = collapse_slice_concat_inner(module, a, cache, mux_budget);
            if na == a { expr } else { module.intern(1, ExprKind::RedAnd(na)) }
        }
        ExprKind::RedOr(a) => {
            let na = collapse_slice_concat_inner(module, a, cache, mux_budget);
            if na == a { expr } else { module.intern(1, ExprKind::RedOr(na)) }
        }
        ExprKind::RedXor(a) => {
            let na = collapse_slice_concat_inner(module, a, cache, mux_budget);
            if na == a { expr } else { module.intern(1, ExprKind::RedXor(na)) }
        }
        ExprKind::Zext { expr: a, width: w } => {
            let na = collapse_slice_concat_inner(module, a, cache, mux_budget);
            if na == a { expr } else { module.intern(node.width, ExprKind::Zext { expr: na, width: w }) }
        }
        ExprKind::Sext { expr: a, width: w } => {
            let na = collapse_slice_concat_inner(module, a, cache, mux_budget);
            if na == a { expr } else { module.intern(node.width, ExprKind::Sext { expr: na, width: w }) }
        }
        ExprKind::MemRead { mem, addr } => {
            let na = collapse_slice_concat_inner(module, addr, cache, mux_budget);
            if na == addr { expr } else { module.intern(node.width, ExprKind::MemRead { mem, addr: na }) }
        }
        ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::Xor(a, b)
        | ExprKind::Add(a, b) | ExprKind::Sub(a, b) | ExprKind::Mul(a, b)
        | ExprKind::UDiv(a, b) | ExprKind::SDiv(a, b) | ExprKind::UMod(a, b) | ExprKind::SMod(a, b)
        | ExprKind::Shl(a, b) | ExprKind::Lshr(a, b) | ExprKind::Ashr(a, b)
        | ExprKind::Eq(a, b) | ExprKind::Ne(a, b)
        | ExprKind::Ult(a, b) | ExprKind::Ule(a, b) | ExprKind::Slt(a, b) | ExprKind::Sle(a, b) => {
            let na = collapse_slice_concat_inner(module, a, cache, mux_budget);
            let nb = collapse_slice_concat_inner(module, b, cache, mux_budget);
            if na == a && nb == b {
                expr
            } else {
                let kind = match node.kind {
                    ExprKind::And(_, _) => ExprKind::And(na, nb),
                    ExprKind::Or(_, _) => ExprKind::Or(na, nb),
                    ExprKind::Xor(_, _) => ExprKind::Xor(na, nb),
                    ExprKind::Add(_, _) => ExprKind::Add(na, nb),
                    ExprKind::Sub(_, _) => ExprKind::Sub(na, nb),
                    ExprKind::Mul(_, _) => ExprKind::Mul(na, nb),
                    ExprKind::UDiv(_, _) => ExprKind::UDiv(na, nb),
                    ExprKind::SDiv(_, _) => ExprKind::SDiv(na, nb),
                    ExprKind::UMod(_, _) => ExprKind::UMod(na, nb),
                    ExprKind::SMod(_, _) => ExprKind::SMod(na, nb),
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
                module.intern(node.width, kind)
            }
        }
        ExprKind::Const(_) | ExprKind::Signal(_) => expr,
    };
    cache.insert(expr, res);
    res
}

/// Extract the exact combinational path predicate under which `expr` retains `Signal(sig)`
/// (indicating an unassigned path / inferred latch inside `always_comb`). Returns `None` if
/// every path assigns `sig` (or if `sig` appears only inside a genuine combinational feedback loop).
fn unassigned_path_cond(module: &mut Module, expr: ExprId, sig: SignalId) -> Option<ExprId> {
    let mut cache: HashMap<ExprId, Option<ExprId>> = HashMap::new();
    unassigned_path_cond_inner(module, expr, sig, &mut cache)
}

fn unassigned_path_cond_inner(
    module: &mut Module,
    expr: ExprId,
    sig: SignalId,
    cache: &mut HashMap<ExprId, Option<ExprId>>,
) -> Option<ExprId> {
    if let Some(&cached) = cache.get(&expr) {
        return cached;
    }
    let res = match module.expr(expr).kind.clone() {
        ExprKind::Signal(s) if s == sig => Some(module.c_bool(true)),
        ExprKind::Slice { expr: inner, .. } => {
            if matches!(module.expr(inner).kind, ExprKind::Signal(s) if s == sig) {
                Some(module.c_bool(true))
            } else {
                None
            }
        }
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            let t = unassigned_path_cond_inner(module, then_val, sig, cache);
            let e = unassigned_path_cond_inner(module, else_val, sig, cache);
            match (t, e) {
                (None, None) => None,
                (Some(tc), None) => Some(module.logic_and(cond, tc)),
                (None, Some(ec)) => {
                    let nc = module.logic_not(cond);
                    Some(module.logic_and(nc, ec))
                }
                (Some(tc), Some(ec)) => {
                    let a = module.logic_and(cond, tc);
                    let nc = module.logic_not(cond);
                    let b = module.logic_and(nc, ec);
                    Some(module.logic_or(a, b))
                }
            }
        }
        ExprKind::Concat(parts) => {
            let mut acc: Option<ExprId> = None;
            for p in parts {
                if let Some(pc) = unassigned_path_cond_inner(module, p, sig, cache) {
                    acc = Some(match acc {
                        None => pc,
                        Some(prev) => module.logic_or(prev, pc),
                    });
                }
            }
            acc
        }
        _ => None,
    };
    cache.insert(expr, res);
    res
}

/// Replace all leaf occurrences of `Signal(target)` inside `expr` with `replacement`.
fn replace_sig_in_expr(
    module: &mut Module,
    expr: ExprId,
    target: SignalId,
    replacement: ExprId,
    cache: &mut HashMap<ExprId, ExprId>,
) -> ExprId {
    if let Some(&r) = cache.get(&expr) {
        return r;
    }
    let node = module.expr(expr).clone();
    let res = match node.kind {
        ExprKind::Signal(s) if s == target => replacement,
        ExprKind::Const(_) | ExprKind::Signal(_) => expr,
        ExprKind::Not(a) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            module.intern(node.width, ExprKind::Not(a))
        }
        ExprKind::Neg(a) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            module.intern(node.width, ExprKind::Neg(a))
        }
        ExprKind::RedAnd(a) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            module.intern(1, ExprKind::RedAnd(a))
        }
        ExprKind::RedOr(a) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            module.intern(1, ExprKind::RedOr(a))
        }
        ExprKind::RedXor(a) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            module.intern(1, ExprKind::RedXor(a))
        }
        ExprKind::Slice { expr: a, hi, lo } => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            module.slice(a, hi, lo)
        }
        ExprKind::Zext { expr: a, width } => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            module.resize(a, width, false)
        }
        ExprKind::Sext { expr: a, width } => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            module.resize(a, width, true)
        }
        ExprKind::MemRead { mem, addr } => {
            let addr = replace_sig_in_expr(module, addr, target, replacement, cache);
            module.intern(node.width, ExprKind::MemRead { mem, addr })
        }
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            let c = replace_sig_in_expr(module, cond, target, replacement, cache);
            let t = replace_sig_in_expr(module, then_val, target, replacement, cache);
            let e = replace_sig_in_expr(module, else_val, target, replacement, cache);
            module.mux(c, t, e)
        }
        ExprKind::Concat(parts) => {
            let mapped: Vec<ExprId> = parts
                .iter()
                .map(|&p| replace_sig_in_expr(module, p, target, replacement, cache))
                .collect();
            module.concat(mapped)
        }
        ExprKind::Add(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::Add(a, b))
        }
        ExprKind::Sub(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::Sub(a, b))
        }
        ExprKind::Mul(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::Mul(a, b))
        }
        ExprKind::UDiv(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::UDiv(a, b))
        }
        ExprKind::SDiv(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::SDiv(a, b))
        }
        ExprKind::UMod(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::UMod(a, b))
        }
        ExprKind::SMod(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::SMod(a, b))
        }
        ExprKind::And(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::And(a, b))
        }
        ExprKind::Or(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::Or(a, b))
        }
        ExprKind::Xor(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::Xor(a, b))
        }
        ExprKind::Shl(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::Shl(a, b))
        }
        ExprKind::Lshr(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::Lshr(a, b))
        }
        ExprKind::Ashr(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(node.width, ExprKind::Ashr(a, b))
        }
        ExprKind::Eq(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(1, ExprKind::Eq(a, b))
        }
        ExprKind::Ne(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(1, ExprKind::Ne(a, b))
        }
        ExprKind::Ult(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(1, ExprKind::Ult(a, b))
        }
        ExprKind::Ule(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(1, ExprKind::Ule(a, b))
        }
        ExprKind::Slt(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(1, ExprKind::Slt(a, b))
        }
        ExprKind::Sle(a, b) => {
            let a = replace_sig_in_expr(module, a, target, replacement, cache);
            let b = replace_sig_in_expr(module, b, target, replacement, cache);
            module.intern(1, ExprKind::Sle(a, b))
        }
    };
    cache.insert(expr, res);
    res
}

fn unwrap_single_stmt(stmt: &Stmt) -> Option<&Stmt> {
    match stmt {
        Stmt::Block { items, .. } if items.len() == 1 => unwrap_single_stmt(&items[0]),
        other => Some(other),
    }
}

fn safe_slice(module: &mut Module, base: ExprId, base_w: u32, hi: u32, lo: u32) -> ExprId {
    let hi = hi.min(65535);
    let lo = lo.min(hi);
    let slice_w = hi.saturating_sub(lo).saturating_add(1);
    if lo >= base_w {
        module.c_u64(slice_w, 0)
    } else if hi >= base_w {
        let ext = module.resize(base, hi + 1, false);
        module.slice(ext, hi, lo)
    } else {
        module.slice(base, hi, lo)
    }
}

/// Widen/narrow a wildcard care-mask (`'1'` = compare, `'0'` = don't-care).
/// When widening a narrower sized wildcard pattern, IEEE 1800 zero-extends the
/// pattern's upper bits with concrete `'0'`s, so the upper mask bits must be
/// `'1'` (must match `'0'`), NOT `'0'` (don't-care).
fn resize_mask_ones(mask: ConstBits, target_w: u32) -> ConstBits {
    let w = target_w.max(1) as usize;
    let s = &mask.bits;
    let resized = if s.len() == w {
        s.clone()
    } else if s.len() > w {
        s[s.len() - w..].to_string()
    } else {
        format!("{}{}", "1".repeat(w - s.len()), s)
    };
    ConstBits::new(target_w.max(1), resized)
}

fn extract_wildcard_const(expr: &Expr, mask_x: bool) -> Option<(ConstBits, ConstBits)> {
    match expr {
        Expr::Const {
            width,
            bits,
            mask_z,
            mask_xz,
            ..
        } => {
            let mask_str = if mask_x {
                mask_xz.as_ref()
            } else {
                mask_z.as_ref()
            }?;
            Some((
                ConstBits::new(*width, bits.clone()),
                ConstBits::new(*width, mask_str.clone()),
            ))
        }
        Expr::Conv {
            width, operand, ..
        } => {
            let (b, m) = extract_wildcard_const(operand, mask_x)?;
            Some((b.resize_zext(*width), resize_mask_ones(m, *width)))
        }
        _ => None,
    }
}

fn is_passthrough_slice(module: &Module, part: ExprId, sig: SignalId, hi: u32, lo: u32) -> bool {
    let sig_w = module.signal(sig).width;
    match module.expr(part).kind {
        ExprKind::Slice {
            expr: inner,
            hi: phi,
            lo: plo,
        } => {
            phi == hi
                && plo == lo
                && matches!(module.expr(inner).kind, ExprKind::Signal(s) if s == sig)
        }
        ExprKind::Signal(s) if s == sig && lo == 0 && hi + 1 == sig_w => true,
        _ => false,
    }
}

fn driven_bit_ranges(module: &Module, sig: SignalId, val: ExprId, width: u32) -> Vec<(u32, u32)> {
    if let ExprKind::Concat(parts) = &module.expr(val).kind {
        let mut ranges = Vec::new();
        let mut cursor = width;
        for &p in parts {
            let pw = module.width(p);
            if pw == 0 || cursor < pw {
                continue;
            }
            let lo = cursor - pw;
            let hi = cursor - 1;
            cursor = lo;
            if !is_passthrough_slice(module, p, sig, hi, lo) {
                ranges.push((hi, lo));
            }
        }
        return ranges;
    }
    if width > 0 && is_passthrough_slice(module, val, sig, width - 1, 0) {
        Vec::new()
    } else {
        vec![(width.saturating_sub(1), 0)]
    }
}

fn merge_comb_slice_driver(
    module: &mut Module,
    sig: SignalId,
    prev: ExprId,
    new_val: ExprId,
) -> (ExprId, Vec<(u32, u32)>) {
    let w = module.signal(sig).width;
    if let ExprKind::Concat(parts) = module.expr(new_val).kind.clone() {
        let mut merged_parts = Vec::with_capacity(parts.len());
        let mut driven = Vec::new();
        let mut cursor = w;
        for p in parts {
            let pw = module.width(p);
            if pw == 0 || cursor < pw {
                continue;
            }
            let lo = cursor - pw;
            let hi = cursor - 1;
            cursor = lo;
            if is_passthrough_slice(module, p, sig, hi, lo) {
                merged_parts.push(module.slice(prev, hi, lo));
            } else {
                merged_parts.push(p);
                driven.push((hi, lo));
            }
        }
        if !merged_parts.is_empty() {
            let combined = module.concat(merged_parts);
            let collapsed = collapse_slice_concat(module, combined);
            return (collapsed, driven);
        }
    }
    if w > 0 && is_passthrough_slice(module, new_val, sig, w - 1, 0) {
        (prev, Vec::new())
    } else {
        (new_val, vec![(w.saturating_sub(1), 0)])
    }
}

fn expr_references_sig(module: &Module, root: ExprId, target: SignalId) -> bool {
    let mut visited: HashSet<ExprId> = HashSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        match &module.expr(id).kind {
            ExprKind::Signal(s) if *s == target => return true,
            ExprKind::Const(_) | ExprKind::Signal(_) => {}
            ExprKind::Not(a)
            | ExprKind::Neg(a)
            | ExprKind::RedAnd(a)
            | ExprKind::RedOr(a)
            | ExprKind::RedXor(a)
            | ExprKind::Zext { expr: a, .. }
            | ExprKind::Sext { expr: a, .. }
            | ExprKind::Slice { expr: a, .. }
            | ExprKind::MemRead { addr: a, .. } => stack.push(*a),
            ExprKind::And(a, b)
            | ExprKind::Or(a, b)
            | ExprKind::Xor(a, b)
            | ExprKind::Add(a, b)
            | ExprKind::Sub(a, b)
            | ExprKind::Mul(a, b)
            | ExprKind::UDiv(a, b)
            | ExprKind::SDiv(a, b)
            | ExprKind::UMod(a, b)
            | ExprKind::SMod(a, b)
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
            ExprKind::Concat(parts) => {
                for &p in parts {
                    stack.push(p);
                }
            }
        }
    }
    false
}

/// Unfold acyclic intra-vector bit-slice dependencies (e.g. binary-tree arbiters like OpenTitan
/// `prim_arbiter_fixed` where `req_tree[0] = req_tree[1] | req_tree[2]` and `req_tree[3..6]` are
/// leaf inputs) by iterating `replace_sig_in_expr` + `collapse_slice_concat` until fixed point.
fn unfold_self_slices(module: &mut Module, expr: ExprId, sig: SignalId) -> ExprId {
    let mut cur = collapse_slice_concat(module, expr);
    if !expr_references_sig(module, cur, sig) {
        return cur;
    }
    // Only unfold when `cur` is a bit-sliced `Concat` (avoid expanding scalar latches `Mux(c, x, sig)`).
    if !matches!(module.expr(cur).kind, ExprKind::Concat(_)) {
        return cur;
    }
    let start_nodes = module.exprs.len();
    for _ in 0..16 {
        let mut cache = HashMap::new();
        let next = replace_sig_in_expr(module, cur, sig, cur, &mut cache);
        let next = collapse_slice_concat(module, next);
        if next == cur {
            return cur;
        }
        if !expr_references_sig(module, next, sig) {
            return next;
        }
        if module.exprs.len().saturating_sub(start_nodes) > 16384 {
            return cur;
        }
        cur = next;
    }
    cur
}

pub fn lower_to_ir(design: &ElaboratedDesign) -> Result<Module> {
    Lowerer::new(&design.module, InstrumentOptions::default()).lower_design(design)
}

pub fn lower_to_ir_with_options(
    design: &ElaboratedDesign,
    inst: InstrumentOptions,
) -> Result<Module> {
    Lowerer::new(&design.module, inst).lower_design(design)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::*;

    fn c_bits(width: u32, signed: bool, bits: &str) -> Expr {
        Expr::Const {
            width,
            signed,
            bits: bits.to_string(),
            mask_z: None,
            mask_xz: None,
            fill_bit: None,
        }
    }

    fn sig_ref(name: &str, width: u32, signed: bool) -> Expr {
        Expr::Ref {
            name: name.to_string(),
            width,
            signed,
        }
    }

    fn bin(op: &str, width: u32, signed: bool, left: Expr, right: Expr) -> Expr {
        Expr::Binary {
            op: op.to_string(),
            width,
            signed,
            left: Box::new(left),
            right: Box::new(right),
        }
    }

    fn un(op: &str, width: u32, signed: bool, operand: Expr) -> Expr {
        Expr::Unary {
            op: op.to_string(),
            width,
            signed,
            operand: Box::new(operand),
        }
    }

    fn sys(name: &str, width: u32, args: Vec<Expr>) -> Expr {
        Expr::Call {
            name: name.to_string(),
            width,
            signed: false,
            args,
        }
    }

    fn assert_exhaustive_ast_tags(expr: &Expr, stmt: &Stmt, aexpr: &AssertionExpr, timing: &TimingJson) {
        let _ = match expr {
            Expr::Const { .. } => "Const",
            Expr::Ref { .. } => "Ref",
            Expr::Conv { .. } => "Conv",
            Expr::Unary { .. } => "Unary",
            Expr::Binary { .. } => "Binary",
            Expr::Inside { .. } => "Inside",
            Expr::ValueRange { .. } => "ValueRange",
            Expr::Streaming { .. } => "Streaming",
            Expr::AssignExpr { .. } => "AssignExpr",
            Expr::Ternary { .. } => "Ternary",
            Expr::Concat { .. } => "Concat",
            Expr::Replicate { .. } => "Replicate",
            Expr::BitSelect { .. } => "BitSelect",
            Expr::MemSelect { .. } => "MemSelect",
            Expr::RangeSelect { .. } => "RangeSelect",
            Expr::FieldSelect { .. } => "FieldSelect",
            Expr::FuncCall { .. } => "FuncCall",
            Expr::Call { .. } => "Call",
            Expr::ConstArray { .. } => "ConstArray",
            Expr::Unsupported { .. } => "Unsupported",
        };
        let _ = match stmt {
            Stmt::Empty => "Empty",
            Stmt::Block { .. } => "Block",
            Stmt::Timed { .. } => "Timed",
            Stmt::Assign { .. } => "Assign",
            Stmt::Nba { .. } => "Nba",
            Stmt::ExprStmt { .. } => "ExprStmt",
            Stmt::If { .. } => "If",
            Stmt::Case { .. } => "Case",
            Stmt::ImmediateAssert { .. } => "ImmediateAssert",
            Stmt::ConcurrentAssert { .. } => "ConcurrentAssert",
            Stmt::ForLoop { .. } => "ForLoop",
            Stmt::RepeatLoop { .. } => "RepeatLoop",
            Stmt::Return { .. } => "Return",
            Stmt::VarDecl { .. } => "VarDecl",
            Stmt::Unsupported { .. } => "Unsupported",
        };
        let _ = match aexpr {
            AssertionExpr::Simple { .. } => "Simple",
            AssertionExpr::SeqWithMatch { .. } => "SeqWithMatch",
            AssertionExpr::FirstMatch { .. } => "FirstMatch",
            AssertionExpr::Conditional { .. } => "Conditional",
            AssertionExpr::Clocking { .. } => "Clocking",
            AssertionExpr::DisableIff { .. } => "DisableIff",
            AssertionExpr::Unary { .. } => "Unary",
            AssertionExpr::Binary { .. } => "Binary",
            AssertionExpr::SeqConcat { .. } => "SeqConcat",
            AssertionExpr::StrongWeak { .. } => "StrongWeak",
            AssertionExpr::Unsupported => "Unsupported",
        };
        let _ = match timing {
            TimingJson::Implicit => "Implicit",
            TimingJson::SignalEvent { .. } => "SignalEvent",
            TimingJson::EventList { .. } => "EventList",
            TimingJson::Other => "Other",
        };
    }

    #[test]
    fn complete_expr_and_operator_lowering_coverage() {
        let a = sig_ref("a", 8, false);
        let b = sig_ref("b", 8, false);
        let sa = sig_ref("sa", 8, true);
        let sb = sig_ref("sb", 8, true);

        let unary_ops = [
            "Plus",
            "Minus",
            "BitwiseNot",
            "LogicalNot",
            "BitwiseAnd",
            "BitwiseNand",
            "BitwiseOr",
            "BitwiseNor",
            "BitwiseXor",
            "BitwiseXnor",
        ];
        let mut exprs: Vec<Expr> = unary_ops
            .iter()
            .map(|op| {
                let w = if op.starts_with("Bitwise") || *op == "LogicalNot" {
                    if *op == "BitwiseNot" { 8 } else { 1 }
                } else {
                    8
                };
                un(op, w, false, a.clone())
            })
            .collect();

        for op in [
            "Add",
            "Subtract",
            "Multiply",
            "Divide",
            "Mod",
            "BinaryAnd",
            "BinaryOr",
            "BinaryXor",
            "BinaryXnor",
            "LogicalAnd",
            "LogicalOr",
            "LogicalImplication",
            "LogicalEquivalence",
            "Equality",
            "CaseEquality",
            "Inequality",
            "CaseInequality",
            "WildcardEquality",
            "WildcardInequality",
            "LessThan",
            "LessThanEqual",
            "GreaterThan",
            "GreaterThanEqual",
            "LogicalShiftLeft",
            "ArithmeticShiftLeft",
            "LogicalShiftRight",
            "ArithmeticShiftRight",
        ] {
            let is_cmp_or_logic = matches!(
                op,
                "LogicalAnd"
                    | "LogicalOr"
                    | "LogicalImplication"
                    | "LogicalEquivalence"
                    | "Equality"
                    | "CaseEquality"
                    | "Inequality"
                    | "CaseInequality"
                    | "WildcardEquality"
                    | "WildcardInequality"
                    | "LessThan"
                    | "LessThanEqual"
                    | "GreaterThan"
                    | "GreaterThanEqual"
            );
            let w = if is_cmp_or_logic { 1 } else { 8 };
            exprs.push(bin(op, w, false, a.clone(), b.clone()));
            if matches!(op, "Divide" | "Mod" | "LessThan" | "LessThanEqual" | "GreaterThan" | "GreaterThanEqual" | "ArithmeticShiftRight") {
                exprs.push(bin(op, w, true, sa.clone(), sb.clone()));
            }
        }
        exprs.push(bin("Power", 8, false, c_bits(8, false, "00000010"), c_bits(8, false, "00000011")));
        exprs.push(bin("WildcardEquality", 1, false, a.clone(), c_bits(8, false, "11110000")));
        exprs.push(Expr::Conv {
            width: 8,
            signed: true,
            operand: Box::new(sig_ref("nibble", 4, false)),
        });
        exprs.push(Expr::Inside {
            width: 1,
            signed: false,
            left: Box::new(a.clone()),
            ranges: vec![
                Expr::ValueRange {
                    width: 8,
                    signed: false,
                    left: Box::new(c_bits(8, false, "00000001")),
                    right: Box::new(c_bits(8, false, "00001010")),
                },
                c_bits(8, false, "00101010"),
            ],
        });
        exprs.push(Expr::Streaming {
            width: 8,
            signed: false,
            slice_size: 4,
            operands: vec![a.clone()],
        });
        exprs.push(Expr::Ternary {
            width: 8,
            signed: false,
            cond: Box::new(sig_ref("cond", 1, false)),
            then: Box::new(a.clone()),
            else_expr: Box::new(b.clone()),
        });
        exprs.push(Expr::Concat {
            width: 8,
            signed: false,
            operands: vec![sig_ref("nibble", 4, false), sig_ref("nibble", 4, false)],
        });
        exprs.push(Expr::Replicate {
            width: 8,
            signed: false,
            count: 2,
            concat: Box::new(sig_ref("nibble", 4, false)),
        });
        exprs.push(Expr::BitSelect {
            width: 1,
            signed: false,
            value: Box::new(a.clone()),
            selector: Box::new(c_bits(3, false, "010")),
            range_left: Some(7),
            range_right: Some(0),
        });
        exprs.push(Expr::MemSelect {
            width: 8,
            signed: false,
            value: Box::new(sig_ref("mem", 8, false)),
            selector: Box::new(c_bits(2, false, "01")),
        });
        exprs.push(Expr::RangeSelect {
            width: 4,
            signed: false,
            value: Box::new(a.clone()),
            sel_kind: "simple".to_string(),
            left_const: Some(7),
            right_const: Some(4),
            left: None,
            right: None,
            range_left: Some(7),
            range_right: Some(0),
        });
        exprs.push(Expr::RangeSelect {
            width: 2,
            signed: false,
            value: Box::new(a.clone()),
            sel_kind: "indexed_up".to_string(),
            left_const: None,
            right_const: Some(2),
            left: Some(Box::new(sig_ref("idx", 2, false))),
            right: Some(Box::new(c_bits(2, false, "10"))),
            range_left: Some(7),
            range_right: Some(0),
        });
        exprs.push(Expr::RangeSelect {
            width: 2,
            signed: false,
            value: Box::new(a.clone()),
            sel_kind: "indexed_down".to_string(),
            left_const: None,
            right_const: Some(2),
            left: Some(Box::new(c_bits(3, false, "101"))),
            right: Some(Box::new(c_bits(2, false, "10"))),
            range_left: Some(7),
            range_right: Some(0),
        });
        exprs.push(Expr::FieldSelect {
            width: 4,
            signed: false,
            bit_offset: 4,
            value: Box::new(a.clone()),
        });
        exprs.push(Expr::FuncCall {
            name: "f_id".to_string(),
            width: 8,
            signed: false,
            params: vec!["x".to_string()],
            args: vec![a.clone()],
            body: Box::new(Stmt::Block {
                label: None,
                items: vec![Stmt::Return {
                    expr: Some(sig_ref("x", 8, false)),
                }],
            }),
        });
        exprs.push(Expr::ConstArray {
            width: 8,
            signed: false,
            range_left: 0,
            range_right: 1,
            elems: vec![c_bits(8, false, "00000001"), c_bits(8, false, "00000010")],
        });
        exprs.push(sys("$initstate", 1, vec![]));
        exprs.push(sys("$anyseq", 8, vec![]));
        exprs.push(sys("$anyconst", 8, vec![]));
        exprs.push(sys("$past", 8, vec![a.clone(), c_bits(32, false, "00000000000000000000000000000001")]));
        exprs.push(sys("$rose", 1, vec![sig_ref("cond", 1, false)]));
        exprs.push(sys("$fell", 1, vec![sig_ref("cond", 1, false)]));
        exprs.push(sys("$stable", 1, vec![a.clone()]));
        exprs.push(sys("$changed", 1, vec![a.clone()]));
        exprs.push(sys("$signed", 8, vec![a.clone()]));
        exprs.push(sys("$unsigned", 8, vec![sa.clone()]));
        exprs.push(sys("$onehot", 1, vec![a.clone()]));
        exprs.push(sys("$onehot0", 1, vec![a.clone()]));
        exprs.push(sys("$countones", 32, vec![a.clone()]));
        exprs.push(sys("$countbits", 32, vec![a.clone(), c_bits(1, false, "1")]));
        exprs.push(sys("$isunknown", 1, vec![a.clone()]));
        exprs.push(sys("$clog2", 32, vec![a.clone()]));
        exprs.push(sys("$bits", 32, vec![a.clone()]));

        let mut assigns = Vec::new();
        let mut signals = vec![
            SignalDecl { name: "a".into(), width: 8, signed: false, direction: "input".into(), init: None, attrs: vec![], is_net: false },
            SignalDecl { name: "b".into(), width: 8, signed: false, direction: "input".into(), init: None, attrs: vec![], is_net: false },
            SignalDecl { name: "sa".into(), width: 8, signed: true, direction: "input".into(), init: None, attrs: vec![], is_net: false },
            SignalDecl { name: "sb".into(), width: 8, signed: true, direction: "input".into(), init: None, attrs: vec![], is_net: false },
            SignalDecl { name: "nibble".into(), width: 4, signed: false, direction: "input".into(), init: None, attrs: vec![], is_net: false },
            SignalDecl { name: "cond".into(), width: 1, signed: false, direction: "input".into(), init: None, attrs: vec![], is_net: false },
            SignalDecl { name: "idx".into(), width: 2, signed: false, direction: "input".into(), init: None, attrs: vec![], is_net: false },
        ];
        for (i, rhs) in exprs.into_iter().enumerate() {
            let w = rhs.width().max(1);
            let sname = format!("o_{i}");
            signals.push(SignalDecl {
                name: sname.clone(),
                width: w,
                signed: false,
                direction: "output".into(),
                init: None,
                attrs: vec![],
                is_net: false,
            });
            assigns.push(ContAssign {
                lhs: sig_ref(&sname, w, false),
                rhs,
                loc: format!("test:{i}"),
            });
        }

        let design = ElaboratedDesign {
            module: "complete_expr_cov".into(),
            signals,
            memories: vec![MemDecl {
                name: "mem".into(),
                data_width: 8,
                depth: 4,
                lo_index: 0,
            }],
            assigns,
            processes: vec![],
        };
        let module = lower_to_ir(&design).expect("lower complete expr matrix");
        assert!(!module.exprs.is_empty());
    }

    #[test]
    fn complete_stmt_lhs_and_sva_lowering_coverage() {
        let clk_ev = TimingJson::SignalEvent {
            edge: "posedge".into(),
            expr: sig_ref("clk", 1, false),
        };
        let cond_s = sig_ref("cond", 1, false);
        let a_s = sig_ref("a", 8, false);
        let q_s = sig_ref("q", 8, false);

        assert_exhaustive_ast_tags(
            &Expr::AssignExpr {
                width: 8,
                signed: false,
                lhs: Box::new(sig_ref("locv", 8, false)),
                rhs: Box::new(a_s.clone()),
            },
            &Stmt::Empty,
            &AssertionExpr::StrongWeak {
                expr: Box::new(AssertionExpr::Simple {
                    expr: cond_s.clone(),
                    repetition: None,
                }),
            },
            &TimingJson::EventList {
                events: vec![clk_ev.clone(), TimingJson::Implicit, TimingJson::Other],
            },
        );

        let all_sva: Vec<AssertionExpr> = vec![
            AssertionExpr::Simple { expr: cond_s.clone(), repetition: None },
            AssertionExpr::SeqWithMatch {
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                repetition: Some(SeqRepetition { kind: "consecutive".into(), min: 2, max: Some(2) }),
            },
            AssertionExpr::SeqWithMatch {
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                repetition: Some(SeqRepetition { kind: "goto".into(), min: 1, max: Some(2) }),
            },
            AssertionExpr::SeqWithMatch {
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                repetition: Some(SeqRepetition { kind: "nonconsecutive".into(), min: 1, max: Some(2) }),
            },
            AssertionExpr::FirstMatch {
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
            },
            AssertionExpr::Conditional {
                cond: cond_s.clone(),
                if_expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                else_expr: Some(Box::new(AssertionExpr::Simple { expr: c_bits(1, false, "1"), repetition: None })),
            },
            AssertionExpr::Clocking {
                clocking: clk_ev.clone(),
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
            },
            AssertionExpr::DisableIff {
                cond: sig_ref("rst", 1, false),
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
            },
            AssertionExpr::Unary {
                op: "Always".into(),
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                range_min: None,
                range_max: None,
            },
            AssertionExpr::Unary {
                op: "Eventually".into(),
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                range_min: None,
                range_max: None,
            },
            AssertionExpr::Unary {
                op: "Nexttime".into(),
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                range_min: None,
                range_max: None,
            },
            AssertionExpr::Unary {
                op: "Not".into(),
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                range_min: None,
                range_max: None,
            },
            AssertionExpr::Binary {
                op: "OverlappedImplication".into(),
                left: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                right: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
            },
            AssertionExpr::Binary {
                op: "NonOverlappedImplication".into(),
                left: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                right: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
            },
            AssertionExpr::Binary {
                op: "And".into(),
                left: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                right: Box::new(AssertionExpr::Simple { expr: c_bits(1, false, "1"), repetition: None }),
            },
            AssertionExpr::Binary {
                op: "Or".into(),
                left: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                right: Box::new(AssertionExpr::Simple { expr: c_bits(1, false, "1"), repetition: None }),
            },
            AssertionExpr::Binary {
                op: "Iff".into(),
                left: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                right: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
            },
            AssertionExpr::Binary {
                op: "UntilWith".into(),
                left: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
                right: Box::new(AssertionExpr::Simple { expr: sig_ref("rst", 1, false), repetition: None }),
            },
            AssertionExpr::SeqConcat {
                elements: vec![
                    SeqElement {
                        delay_min: 0,
                        delay_max: None,
                        expr: AssertionExpr::Simple { expr: cond_s.clone(), repetition: None },
                    },
                    SeqElement {
                        delay_min: 1,
                        delay_max: Some(2),
                        expr: AssertionExpr::Simple { expr: cond_s.clone(), repetition: None },
                    },
                ],
            },
            AssertionExpr::StrongWeak {
                expr: Box::new(AssertionExpr::Simple { expr: cond_s.clone(), repetition: None }),
            },
        ];

        let mut sva_stmts: Vec<Stmt> = all_sva
            .into_iter()
            .enumerate()
            .map(|(i, prop)| Stmt::ConcurrentAssert {
                assert_kind: "assert".into(),
                prop,
                loc: format!("sva:{i}"),
            })
            .collect();
        sva_stmts.push(Stmt::ImmediateAssert {
            assert_kind: "assume".into(),
            cond: cond_s.clone(),
            loc: "imm:0".into(),
        });

        let comb_stmts = Stmt::Block {
            label: Some("comb_blk".into()),
            items: vec![
                Stmt::Empty,
                Stmt::VarDecl {
                    name: "locv".into(),
                    width: 8,
                    signed: false,
                    init: Some(c_bits(8, false, "00000000")),
                },
                Stmt::ExprStmt {
                    expr: Expr::AssignExpr {
                        width: 8,
                        signed: false,
                        lhs: Box::new(sig_ref("locv", 8, false)),
                        rhs: Box::new(a_s.clone()),
                    },
                },
                Stmt::If {
                    check: "unique".into(),
                    loc: "if:0".into(),
                    cond: cond_s.clone(),
                    then: Box::new(Stmt::Assign {
                        loc: "as:0".into(),
                        lhs: sig_ref("comb_o", 8, false),
                        rhs: sig_ref("locv", 8, false),
                    }),
                    else_branch: Some(Box::new(Stmt::Case {
                        check: "none".into(),
                        loc: "case:0".into(),
                        case_kind: "casez".into(),
                        expr: sig_ref("a", 8, false),
                        items: vec![CaseItem {
                            exprs: vec![c_bits(8, false, "00000000")],
                            body: Stmt::Assign {
                                loc: "as:1".into(),
                                lhs: sig_ref("comb_o", 8, false),
                                rhs: c_bits(8, false, "11111111"),
                            },
                        }],
                        default: Some(Box::new(Stmt::Assign {
                            loc: "as:2".into(),
                            lhs: sig_ref("comb_o", 8, false),
                            rhs: a_s.clone(),
                        })),
                    })),
                },
                Stmt::ForLoop {
                    loc: "for:0".into(),
                    loop_var: Some("k".into()),
                    init: Some(c_bits(32, true, &"0".repeat(32))),
                    stop: Some(bin(
                        "LessThan",
                        1,
                        true,
                        sig_ref("k", 32, true),
                        c_bits(32, true, "00000000000000000000000000000010"),
                    )),
                    step: Some(un("Postincrement", 32, true, sig_ref("k", 32, true))),
                    body: Some(Box::new(Stmt::Assign {
                        loc: "for_as:0".into(),
                        lhs: Expr::RangeSelect {
                            width: 4,
                            signed: false,
                            value: Box::new(sig_ref("lhs_vec", 8, false)),
                            sel_kind: "indexed_up".into(),
                            left_const: None,
                            right_const: Some(4),
                            left: Some(Box::new(bin(
                                "Multiply",
                                32,
                                true,
                                sig_ref("k", 32, true),
                                c_bits(32, true, "00000000000000000000000000000100"),
                            ))),
                            right: Some(Box::new(c_bits(32, true, "00000000000000000000000000000100"))),
                            range_left: Some(7),
                            range_right: Some(0),
                        },
                        rhs: Expr::FieldSelect {
                            width: 4,
                            signed: false,
                            bit_offset: 0,
                            value: Box::new(a_s.clone()),
                        },
                    })),
                },
                Stmt::RepeatLoop {
                    count: 2,
                    body: Box::new(Stmt::Assign {
                        loc: "rep:0".into(),
                        lhs: Expr::Concat {
                            width: 8,
                            signed: false,
                            operands: vec![sig_ref("cat_hi", 4, false), sig_ref("cat_lo", 4, false)],
                        },
                        rhs: a_s.clone(),
                    }),
                },
            ],
        };

        let ff_body = Stmt::Timed {
            timing: Box::new(clk_ev),
            body: Box::new(Stmt::Block {
                label: None,
                items: {
                    let mut v = vec![
                        Stmt::Nba {
                            loc: "nba:0".into(),
                            lhs: q_s.clone(),
                            rhs: a_s.clone(),
                        },
                        Stmt::Nba {
                            loc: "nba:mem".into(),
                            lhs: Expr::MemSelect {
                                width: 8,
                                signed: false,
                                value: Box::new(sig_ref("mem", 8, false)),
                                selector: Box::new(sig_ref("cond", 1, false)),
                            },
                            rhs: a_s,
                        },
                    ];
                    v.extend(sva_stmts);
                    v
                },
            }),
        };

        let design = ElaboratedDesign {
            module: "complete_stmt_sva_cov".into(),
            signals: vec![
                SignalDecl { name: "clk".into(), width: 1, signed: false, direction: "input".into(), init: None, attrs: vec![], is_net: false },
                SignalDecl { name: "rst".into(), width: 1, signed: false, direction: "input".into(), init: None, attrs: vec![], is_net: false },
                SignalDecl { name: "cond".into(), width: 1, signed: false, direction: "input".into(), init: None, attrs: vec![], is_net: false },
                SignalDecl { name: "a".into(), width: 8, signed: false, direction: "input".into(), init: None, attrs: vec![], is_net: false },
                SignalDecl { name: "comb_o".into(), width: 8, signed: false, direction: "output".into(), init: None, attrs: vec![], is_net: false },
                SignalDecl { name: "lhs_vec".into(), width: 8, signed: false, direction: "output".into(), init: None, attrs: vec![], is_net: false },
                SignalDecl { name: "cat_hi".into(), width: 4, signed: false, direction: "output".into(), init: None, attrs: vec![], is_net: false },
                SignalDecl { name: "cat_lo".into(), width: 4, signed: false, direction: "output".into(), init: None, attrs: vec![], is_net: false },
                SignalDecl { name: "q".into(), width: 8, signed: false, direction: "output".into(), init: None, attrs: vec![], is_net: false },
            ],
            memories: vec![MemDecl {
                name: "mem".into(),
                data_width: 8,
                depth: 4,
                lo_index: 0,
            }],
            assigns: vec![],
            processes: vec![
                ProcessDecl { kind: "always_comb".into(), body: comb_stmts },
                ProcessDecl { kind: "always_ff".into(), body: ff_body },
            ],
        };
        let module = lower_to_ir(&design).expect("lower complete stmt + sva matrix");
        assert!(!module.properties.is_empty());
    }

    #[test]
    fn complete_error_paths_and_unsupported_variants() {
        let base_signals = vec![SignalDecl {
            name: "x".into(),
            width: 8,
            signed: false,
            direction: "output".into(),
            init: None,
            attrs: vec![],
            is_net: false,
        }];
        let err_expr = ElaboratedDesign {
            module: "err_expr".into(),
            signals: vec![SignalDecl {
                name: "x".into(),
                width: 8,
                signed: false,
                direction: "output".into(),
                init: None,
                attrs: vec![],
                is_net: false,
            }],
            memories: vec![],
            assigns: vec![ContAssign {
                lhs: sig_ref("x", 8, false),
                rhs: Expr::Unsupported { width: 8, signed: false },
                loc: "err:0".into(),
            }],
            processes: vec![],
        };
        assert!(lower_to_ir(&err_expr).is_err());

        let err_stmt = ElaboratedDesign {
            module: "err_stmt".into(),
            signals: base_signals,
            memories: vec![],
            assigns: vec![],
            processes: vec![ProcessDecl {
                kind: "always_comb".into(),
                body: Stmt::Unsupported { loc: "err_stmt:0".into() },
            }],
        };
        assert!(lower_to_ir(&err_stmt).is_err());

        let err_assert = ElaboratedDesign {
            module: "err_assert".into(),
            signals: vec![SignalDecl {
                name: "clk".into(),
                width: 1,
                signed: false,
                direction: "input".into(),
                init: None,
                attrs: vec![],
                is_net: false,
            }],
            memories: vec![],
            assigns: vec![],
            processes: vec![ProcessDecl {
                kind: "always_ff".into(),
                body: Stmt::Timed {
                    timing: Box::new(TimingJson::SignalEvent {
                        edge: "posedge".into(),
                        expr: sig_ref("clk", 1, false),
                    }),
                    body: Box::new(Stmt::ConcurrentAssert {
                        assert_kind: "assert".into(),
                        prop: AssertionExpr::Unsupported,
                        loc: "err_sva:0".into(),
                    }),
                },
            }],
        };
        assert!(lower_to_ir(&err_assert).is_err());
    }
}
