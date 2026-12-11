use anyhow::{bail, Result};
use vf_ir::{Module, PropertyKind};
use vf_smt::smt2;
use vf_smt::solver::{SatResult, SmtSolver, TraceFrame};

#[derive(Debug, Clone)]
pub struct BmcConfig {
    pub depth: usize,
    pub solver: String,
    /// Skip checking assertions during cycles `0..skip` (SymbiYosys `skip N`).
    pub skip: usize,
    /// Append N extra cycles after a failing assertion in the counterexample trace (SymbiYosys `append N`).
    pub append: usize,
}

impl Default for BmcConfig {
    fn default() -> Self {
        Self {
            depth: 20,
            solver: "z3".to_string(),
            skip: 0,
            append: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub enum BmcOutcome {
    Pass {
        depth: usize,
    },
    Fail {
        property: String,
        step: usize,
        trace: Vec<TraceFrame>,
    },
    AssumptionsUnsat {
        step: usize,
    },
    Unknown {
        step: usize,
    },
}

pub fn run_bmc(m: &Module, cfg: &BmcConfig) -> Result<BmcOutcome> {
    let assert_indices: Vec<usize> = m
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PropertyKind::Assert)
        .map(|(i, _)| i)
        .collect();

    let mut solver = SmtSolver::spawn(&cfg.solver)?;
    solver.send(&smt2::header(m))?;
    let has_assumes = m.properties.iter().any(|p| p.kind == PropertyKind::Assume);
    let mut step_caches: Vec<smt2::StepCache> = Vec::with_capacity(cfg.depth);
    vf_ir::log::verbose(
        "bmc",
        format_args!(
            "starting BMC on `{}` (depth={}, skip={}, asserts={}, solver={})",
            m.name,
            cfg.depth,
            cfg.skip,
            assert_indices.len(),
            cfg.solver
        ),
    );

    for t in 0..cfg.depth {
        let step_t0 = std::time::Instant::now();
        let mut sc = smt2::StepCache::new(t);
        let step_smt = if t == 0 {
            smt2::encode_step_cached(m, t, true, None, &mut sc, None)
        } else {
            let prev_c = &mut step_caches[t - 1];
            smt2::encode_step_cached(m, t, false, Some(t - 1), &mut sc, Some(prev_c))
        };
        solver.send(&step_smt)?;
        solver.send(&smt2::encode_assumes_cached(m, t, &mut sc))?;

        if assert_indices.is_empty() || t < cfg.skip {
            if t == 0 && solver.check_sat()? == SatResult::Unsat {
                return Ok(BmcOutcome::AssumptionsUnsat { step: t });
            }
            step_caches.push(sc);
            continue;
        }

        solver.push()?;
        let mut q_cache = sc.clone();
        let mut fail_syms = Vec::with_capacity(assert_indices.len());
        for (ai, &idx) in assert_indices.iter().enumerate() {
            let (defs, fail) = smt2::encode_assert_failure_cached(m, idx, t, &mut q_cache);
            solver.send(&defs)?;
            let sym = format!("bmcf_{t}_{ai}");
            solver.send(&format!("(declare-fun {sym} () Bool)\n(assert (= {sym} {fail}))\n"))?;
            fail_syms.push(sym);
        }
        let disj = if fail_syms.len() == 1 {
            fail_syms[0].clone()
        } else {
            format!("(or {})", fail_syms.join(" "))
        };
        solver.send(&format!("(assert {disj})\n"))?;

        match solver.check_sat()? {
            SatResult::Sat => {
                // Identify the exact failing property from the current SAT model before `append` or `pop`!
                let failed_name = if assert_indices.len() == 1 {
                    m.properties[assert_indices[0]].name.clone()
                } else {
                    let vals = solver.get_raw_values(&fail_syms)?;
                    assert_indices
                        .iter()
                        .zip(fail_syms.iter())
                        .find_map(|(&idx, sym)| {
                            vals.iter()
                                .find(|(k_name, v)| k_name == sym && v.trim() == "true")
                                .map(|_| m.properties[idx].name.clone())
                        })
                        .unwrap_or_else(|| m.properties[assert_indices[0]].name.clone())
                };
                // Extract pre-append trace first so an UNSAT `append` never loses the counterexample!
                let base_trace = solver.extract_trace(m, t + 1)?;
                let mut trace = base_trace;
                if cfg.append > 0 {
                    solver.push()?;
                    for extra in 1..=cfg.append {
                        let nt = t + extra;
                        solver.send(&smt2::encode_step(m, nt, false, Some(nt - 1)))?;
                        solver.send(&smt2::encode_assumes(m, nt))?;
                    }
                    if solver.check_sat()? == SatResult::Sat {
                        trace = solver.extract_trace(m, t + 1 + cfg.append)?;
                    }
                    solver.pop()?;
                }
                solver.pop()?;

                return Ok(BmcOutcome::Fail {
                    property: failed_name,
                    step: t,
                    trace,
                });
            }
            SatResult::Unknown => {
                solver.pop()?;
                vf_ir::log::verbose(
                    "bmc",
                    format_args!(
                        "step {t}/{}: UNKNOWN ({:.1} ms)",
                        cfg.depth,
                        step_t0.elapsed().as_secs_f64() * 1000.0
                    ),
                );
                return Ok(BmcOutcome::Unknown { step: t });
            }
            SatResult::Unsat => {
                solver.pop()?;
                vf_ir::log::verbose(
                    "bmc",
                    format_args!(
                        "step {t}/{}: UNSAT ({:.1} ms)",
                        cfg.depth,
                        step_t0.elapsed().as_secs_f64() * 1000.0
                    ),
                );
                // Check assumptions at t == 0 and once at the final depth (by monotonicity, SAT at
                // depth-1 guarantees assumptions were satisfiable on all steps 0..depth without
                // paying K redundant SAT checks!).
                if t == 0 || (has_assumes && t + 1 == cfg.depth) {
                    match solver.check_sat()? {
                        SatResult::Unsat => return Ok(BmcOutcome::AssumptionsUnsat { step: t }),
                        SatResult::Unknown => return Ok(BmcOutcome::Unknown { step: t }),
                        SatResult::Sat => {}
                    }
                }
            }
        }
        step_caches.push(sc);
    }

    if assert_indices.is_empty() && cfg.depth == 0 {
        bail!("depth must be >= 1");
    }

    Ok(BmcOutcome::Pass { depth: cfg.depth })
}

fn mask_u128(width: u32) -> u128 {
    if width >= 128 {
        u128::MAX
    } else if width == 0 {
        0
    } else {
        (1u128 << width) - 1
    }
}

fn sext_u128(val: u128, width: u32) -> i128 {
    if width == 0 || width >= 128 {
        return val as i128;
    }
    let shift = 128 - width;
    ((val << shift) as i128) >> shift
}

fn eval_expr_u128(
    m: &vf_ir::Module,
    id: vf_ir::ExprId,
    sig_vals: &[u128],
    mem_vals: &[Vec<u128>],
    cache: &mut [Option<u128>],
) -> u128 {
    if let Some(v) = cache[id.0] {
        return v;
    }
    let node = &m.exprs[id.0];
    let w = node.width;
    let mask = mask_u128(w);
    let v = match &node.kind {
        vf_ir::ExprKind::Const(c) => c.to_u128().unwrap_or(0) & mask,
        vf_ir::ExprKind::Signal(s) => sig_vals[s.0] & mask,
        vf_ir::ExprKind::Not(a) => (!eval_expr_u128(m, *a, sig_vals, mem_vals, cache)) & mask,
        vf_ir::ExprKind::Neg(a) => {
            eval_expr_u128(m, *a, sig_vals, mem_vals, cache).wrapping_neg() & mask
        }
        vf_ir::ExprKind::RedAnd(a) => {
            let aw = m.exprs[a.0].width;
            u128::from(eval_expr_u128(m, *a, sig_vals, mem_vals, cache) == mask_u128(aw))
        }
        vf_ir::ExprKind::RedOr(a) => {
            u128::from(eval_expr_u128(m, *a, sig_vals, mem_vals, cache) != 0)
        }
        vf_ir::ExprKind::RedXor(a) => {
            u128::from(eval_expr_u128(m, *a, sig_vals, mem_vals, cache).count_ones() & 1)
        }
        vf_ir::ExprKind::Add(a, b) => eval_expr_u128(m, *a, sig_vals, mem_vals, cache)
            .wrapping_add(eval_expr_u128(m, *b, sig_vals, mem_vals, cache))
            & mask,
        vf_ir::ExprKind::Sub(a, b) => eval_expr_u128(m, *a, sig_vals, mem_vals, cache)
            .wrapping_sub(eval_expr_u128(m, *b, sig_vals, mem_vals, cache))
            & mask,
        vf_ir::ExprKind::Mul(a, b) => eval_expr_u128(m, *a, sig_vals, mem_vals, cache)
            .wrapping_mul(eval_expr_u128(m, *b, sig_vals, mem_vals, cache))
            & mask,
        vf_ir::ExprKind::UDiv(a, b) => {
            let bv = eval_expr_u128(m, *b, sig_vals, mem_vals, cache);
            if bv == 0 {
                mask
            } else {
                (eval_expr_u128(m, *a, sig_vals, mem_vals, cache) / bv) & mask
            }
        }
        vf_ir::ExprKind::SDiv(a, b) => {
            let aw = m.exprs[a.0].width;
            let av = sext_u128(eval_expr_u128(m, *a, sig_vals, mem_vals, cache), aw);
            let bv = sext_u128(eval_expr_u128(m, *b, sig_vals, mem_vals, cache), aw);
            if bv == 0 {
                // Match SMT-LIB2 `bvsdiv`: -1 (mask) if a >= 0, +1 if a < 0.
                if av < 0 { 1 & mask } else { mask }
            } else {
                (av.wrapping_div(bv) as u128) & mask
            }
        }
        vf_ir::ExprKind::UMod(a, b) => {
            let av = eval_expr_u128(m, *a, sig_vals, mem_vals, cache);
            let bv = eval_expr_u128(m, *b, sig_vals, mem_vals, cache);
            if bv == 0 {
                av & mask
            } else {
                (av % bv) & mask
            }
        }
        vf_ir::ExprKind::SMod(a, b) => {
            let aw = m.exprs[a.0].width;
            let raw_a = eval_expr_u128(m, *a, sig_vals, mem_vals, cache);
            let av = sext_u128(raw_a, aw);
            let bv = sext_u128(eval_expr_u128(m, *b, sig_vals, mem_vals, cache), aw);
            if bv == 0 {
                raw_a & mask
            } else {
                (av.wrapping_rem(bv) as u128) & mask
            }
        }
        vf_ir::ExprKind::And(a, b) => {
            (eval_expr_u128(m, *a, sig_vals, mem_vals, cache)
                & eval_expr_u128(m, *b, sig_vals, mem_vals, cache))
                & mask
        }
        vf_ir::ExprKind::Or(a, b) => {
            (eval_expr_u128(m, *a, sig_vals, mem_vals, cache)
                | eval_expr_u128(m, *b, sig_vals, mem_vals, cache))
                & mask
        }
        vf_ir::ExprKind::Xor(a, b) => {
            (eval_expr_u128(m, *a, sig_vals, mem_vals, cache)
                ^ eval_expr_u128(m, *b, sig_vals, mem_vals, cache))
                & mask
        }
        vf_ir::ExprKind::Shl(a, b) => {
            let sh = eval_expr_u128(m, *b, sig_vals, mem_vals, cache);
            if sh >= 128 {
                0
            } else {
                (eval_expr_u128(m, *a, sig_vals, mem_vals, cache) << sh) & mask
            }
        }
        vf_ir::ExprKind::Lshr(a, b) => {
            let sh = eval_expr_u128(m, *b, sig_vals, mem_vals, cache);
            if sh >= 128 {
                0
            } else {
                (eval_expr_u128(m, *a, sig_vals, mem_vals, cache) >> sh) & mask
            }
        }
        vf_ir::ExprKind::Ashr(a, b) => {
            let aw = m.exprs[a.0].width;
            let sh = eval_expr_u128(m, *b, sig_vals, mem_vals, cache).min(127) as u32;
            let av = sext_u128(eval_expr_u128(m, *a, sig_vals, mem_vals, cache), aw);
            ((av >> sh) as u128) & mask
        }
        vf_ir::ExprKind::Eq(a, b) => u128::from(
            eval_expr_u128(m, *a, sig_vals, mem_vals, cache)
                == eval_expr_u128(m, *b, sig_vals, mem_vals, cache),
        ),
        vf_ir::ExprKind::Ne(a, b) => u128::from(
            eval_expr_u128(m, *a, sig_vals, mem_vals, cache)
                != eval_expr_u128(m, *b, sig_vals, mem_vals, cache),
        ),
        vf_ir::ExprKind::Ult(a, b) => u128::from(
            eval_expr_u128(m, *a, sig_vals, mem_vals, cache)
                < eval_expr_u128(m, *b, sig_vals, mem_vals, cache),
        ),
        vf_ir::ExprKind::Ule(a, b) => u128::from(
            eval_expr_u128(m, *a, sig_vals, mem_vals, cache)
                <= eval_expr_u128(m, *b, sig_vals, mem_vals, cache),
        ),
        vf_ir::ExprKind::Slt(a, b) => {
            let aw = m.exprs[a.0].width;
            u128::from(
                sext_u128(eval_expr_u128(m, *a, sig_vals, mem_vals, cache), aw)
                    < sext_u128(eval_expr_u128(m, *b, sig_vals, mem_vals, cache), aw),
            )
        }
        vf_ir::ExprKind::Sle(a, b) => {
            let aw = m.exprs[a.0].width;
            u128::from(
                sext_u128(eval_expr_u128(m, *a, sig_vals, mem_vals, cache), aw)
                    <= sext_u128(eval_expr_u128(m, *b, sig_vals, mem_vals, cache), aw),
            )
        }
        vf_ir::ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            if eval_expr_u128(m, *cond, sig_vals, mem_vals, cache) != 0 {
                eval_expr_u128(m, *then_val, sig_vals, mem_vals, cache) & mask
            } else {
                eval_expr_u128(m, *else_val, sig_vals, mem_vals, cache) & mask
            }
        }
        vf_ir::ExprKind::Concat(parts) => {
            let mut acc = 0u128;
            for &p in parts {
                let pw = m.exprs[p.0].width;
                let pv = eval_expr_u128(m, p, sig_vals, mem_vals, cache);
                acc = if pw >= 128 { pv } else { (acc << pw) | pv };
            }
            acc & mask
        }
        vf_ir::ExprKind::Slice { expr, hi, lo } => {
            let ev = eval_expr_u128(m, *expr, sig_vals, mem_vals, cache);
            let sw = hi - lo + 1;
            (ev >> lo) & mask_u128(sw)
        }
        vf_ir::ExprKind::Zext { expr, .. } => {
            eval_expr_u128(m, *expr, sig_vals, mem_vals, cache) & mask
        }
        vf_ir::ExprKind::Sext { expr, .. } => {
            let sw = m.exprs[expr.0].width;
            (sext_u128(eval_expr_u128(m, *expr, sig_vals, mem_vals, cache), sw) as u128) & mask
        }
        vf_ir::ExprKind::MemRead { mem, addr } => {
            let a = eval_expr_u128(m, *addr, sig_vals, mem_vals, cache) as usize;
            mem_vals
                .get(mem.0)
                .and_then(|arr| arr.get(a))
                .copied()
                .unwrap_or(0)
                & mask
        }
    };
    cache[id.0] = Some(v);
    v
}

/// Hybrid Fuzz + BMC deep bug hunter:
/// runs a fast concrete random simulation for `fuzz_cycles` cycles (honoring all `Assume`s)
/// to catch deep state-space bugs far beyond normal BMC depth, then falls back to `run_bmc`.
pub fn run_fuzz_bmc(m: &Module, cfg: &BmcConfig, fuzz_cycles: usize) -> Result<BmcOutcome> {
    if fuzz_cycles > 0
        && m.signals.iter().all(|s| s.width <= 128)
        && m.exprs.iter().all(|e| e.width <= 128)
        && m.comb_mem_writes.is_empty()
        && m.ffs.iter().all(|f| f.async_reset.is_none())
    {
        let mut rng: u64 = 0x9e3779b97f4a7c15;
        let mut next_rand = || -> u128 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let hi = rng as u128;
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (hi << 64) | (rng as u128)
        };

        let mut sig_vals = vec![0u128; m.signals.len()];
        for s in &m.signals {
            if let Some(c) = &s.init {
                sig_vals[s.id.0] = c.to_u128().unwrap_or(0);
            } else if s.kind == vf_ir::SignalKind::AnyConst {
                sig_vals[s.id.0] = next_rand() & mask_u128(s.width);
            }
        }
        for ff in &m.ffs {
            if let Some(c) = &ff.init {
                sig_vals[ff.signal.0] = c.to_u128().unwrap_or(0);
            }
        }

        let mut mem_vals: Vec<Vec<u128>> = m
            .memories
            .iter()
            .map(|mem| {
                let mut arr = vec![0u128; mem.depth as usize];
                for (idx, c) in &mem.init {
                    if (*idx as usize) < arr.len() {
                        arr[*idx as usize] = c.to_u128().unwrap_or(0);
                    }
                }
                arr
            })
            .collect();

        let mut trace = Vec::with_capacity(fuzz_cycles.min(256));
        let mut assumptions_violated = false;

        for t in 0..fuzz_cycles {
            // Randomize primary inputs & AnySeq each cycle (bias reset high at cycle 0 if named rst/reset).
            for s in &m.signals {
                if matches!(s.kind, vf_ir::SignalKind::Input | vf_ir::SignalKind::AnySeq) {
                    if s.is_clock {
                        sig_vals[s.id.0] = 0;
                    } else {
                        sig_vals[s.id.0] = next_rand() & mask_u128(s.width);
                    }
                }
            }

            // Evaluate combinational logic in topological order.
            let mut cache = vec![None; m.exprs.len()];
            for ca in &m.comb {
                let v = eval_expr_u128(m, ca.value, &sig_vals, &mem_vals, &mut cache);
                sig_vals[ca.signal.0] = v;
                // Invalidate cached reads of this combinational signal if referenced later.
                cache.fill(None);
            }

            // Check assumptions: if any assumption fails on this random trace, abort fuzzing and use BMC.
            for p in &m.properties {
                if p.kind == PropertyKind::Assume {
                    let en = eval_expr_u128(m, p.en, &sig_vals, &mem_vals, &mut cache);
                    let cond = eval_expr_u128(m, p.cond, &sig_vals, &mem_vals, &mut cache);
                    if en != 0 && cond == 0 {
                        assumptions_violated = true;
                        break;
                    }
                }
            }
            if assumptions_violated {
                break;
            }

            let frame_vals: Vec<(String, vf_ir::ConstBits)> = m
                .signals
                .iter()
                .filter(|s| !s.name.starts_with('$'))
                .map(|s| {
                    (
                        s.name.clone(),
                        vf_ir::ConstBits::from_u128(s.width, sig_vals[s.id.0]),
                    )
                })
                .collect();
            trace.push(TraceFrame {
                step: t,
                values: frame_vals,
            });

            // Check assertions (after skip cycles).
            if t >= cfg.skip {
                for p in &m.properties {
                    if p.kind == PropertyKind::Assert {
                        let en = eval_expr_u128(m, p.en, &sig_vals, &mem_vals, &mut cache);
                        let cond = eval_expr_u128(m, p.cond, &sig_vals, &mem_vals, &mut cache);
                        if en != 0 && cond == 0 {
                            return Ok(BmcOutcome::Fail {
                                property: p.name.clone(),
                                step: t,
                                trace,
                            });
                        }
                    }
                }
            }

            // Compute next-state FF & memory updates.
            let mut next_ffs = Vec::with_capacity(m.ffs.len());
            for ff in &m.ffs {
                let v = eval_expr_u128(m, ff.next, &sig_vals, &mem_vals, &mut cache);
                next_ffs.push((ff.signal.0, v));
            }
            let mut next_mems = Vec::with_capacity(m.mem_writes.len());
            for mw in &m.mem_writes {
                let en = eval_expr_u128(m, mw.enable, &sig_vals, &mem_vals, &mut cache);
                if en != 0 {
                    let addr = eval_expr_u128(m, mw.addr, &sig_vals, &mem_vals, &mut cache) as usize;
                    let data = eval_expr_u128(m, mw.data, &sig_vals, &mem_vals, &mut cache);
                    next_mems.push((mw.mem.0, addr, data));
                }
            }
            for (idx, v) in next_ffs {
                sig_vals[idx] = v;
            }
            for (mid, addr, data) in next_mems {
                if let Some(arr) = mem_vals.get_mut(mid) {
                    if addr < arr.len() {
                        arr[addr] = data;
                    }
                }
            }
        }
    }

    run_bmc(m, cfg)
}
