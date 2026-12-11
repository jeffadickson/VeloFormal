use anyhow::Result;
use std::sync::Arc;
use vf_ir::{Module, PropertyKind};
use vf_smt::smt2;
use vf_smt::solver::{CancelToken, SatResult, SmtSolver, TraceFrame};

#[derive(Debug, Clone)]
pub struct ProveConfig {
    pub max_k: usize,
    pub solver: String,
}

impl Default for ProveConfig {
    fn default() -> Self {
        Self {
            max_k: 20,
            solver: "z3".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ProveOutcome {
    /// Unbounded safety proof established by k-induction!
    Proved {
        k: usize,
    },
    /// Counterexample found in the base case.
    Fail {
        property: String,
        step: usize,
        trace: Vec<TraceFrame>,
    },
    AssumptionsUnsat {
        step: usize,
    },
    /// Neither proved nor falsified within `max_k`.
    Unknown {
        max_k: usize,
    },
}

/// k-Induction unbounded safety prover (base case + inductive step, analogous to `sby mode prove`).
pub fn run_kinduction(m: &Module, cfg: &ProveConfig) -> Result<ProveOutcome> {
    run_kinduction_cancellable(m, cfg, None)
}

/// Complete finite-state k-induction with simple-path (unique-state) constraints
/// (`state(k) != state(j)` for all `0 <= j < k`), equivalent to SymbiYosys `smtbmc --unique`.
pub fn run_kinduction_unique(m: &Module, cfg: &ProveConfig) -> Result<ProveOutcome> {
    run_kinduction_inner(m, cfg, None, true).map(|(out, _)| out)
}

/// Cancellable k-induction runner used by the parallel portfolio so losing solver subprocesses
/// terminate immediately when another engine finishes first.
pub fn run_kinduction_cancellable(
    m: &Module,
    cfg: &ProveConfig,
    cancel: Option<Arc<CancelToken>>,
) -> Result<ProveOutcome> {
    run_kinduction_with_unproved(m, cfg, cancel).map(|(out, _)| out)
}

/// Run k-induction and, when returning `Unknown`, also report the property indices
/// in `m.properties` that were not yet proved at the final induction depth.
pub fn run_kinduction_with_unproved(
    m: &Module,
    cfg: &ProveConfig,
    cancel: Option<Arc<CancelToken>>,
) -> Result<(ProveOutcome, Vec<usize>)> {
    match run_kinduction_inner(m, cfg, cancel.clone(), false) {
        Ok(out) => Ok(out),
        Err(_) if cancel.as_ref().is_some_and(|c| c.is_cancelled()) => {
            Ok((ProveOutcome::Unknown { max_k: 0 }, Vec::new()))
        }
        Err(e) => Err(e),
    }
}

/// Clone `m`, retaining only `Assume` properties and the still-unproved `Assert` properties
/// indexed by `unproved`, then run `coi_prune` to isolate the unproved safety obligations.
pub fn reduce_to_unproved_asserts(m: &Module, unproved: &[usize]) -> Module {
    let keep_set: std::collections::HashSet<usize> = unproved.iter().copied().collect();
    let mut reduced = m.clone();
    reduced.properties = m
        .properties
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match p.kind {
            PropertyKind::Assume => Some(p.clone()),
            PropertyKind::Assert if keep_set.contains(&i) => Some(p.clone()),
            _ => None,
        })
        .collect();
    vf_ir::passes::coi_prune(&mut reduced);
    reduced
}

fn run_kinduction_inner(
    m: &Module,
    cfg: &ProveConfig,
    cancel: Option<Arc<CancelToken>>,
    unique_states: bool,
) -> Result<(ProveOutcome, Vec<usize>)> {
    let assert_indices: Vec<usize> = m
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PropertyKind::Assert)
        .map(|(i, _)| i)
        .collect();

    if assert_indices.is_empty() {
        return Ok((ProveOutcome::Proved { k: 0 }, Vec::new()));
    }
    if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
        return Ok((ProveOutcome::Unknown { max_k: 0 }, Vec::new()));
    }

    let mut base = SmtSolver::spawn_with_cancel(&cfg.solver, cancel.clone())?;
    base.send(&smt2::header(m))?;

    let mut ind = SmtSolver::spawn_with_cancel(&cfg.solver, cancel.clone())?;
    ind.send(&smt2::header(m))?;

    let init_sig = m.find_signal("$initstate");
    let mut base_caches: Vec<smt2::StepCache> = Vec::with_capacity(cfg.max_k);
    let mut ind_caches: Vec<smt2::StepCache> = Vec::with_capacity(cfg.max_k);
    vf_ir::log::verbose(
        "kind",
        format_args!(
            "starting k-induction{} on `{}` (max_k={}, asserts={}, ffs={}, solver={})",
            if unique_states { " --unique" } else { "" },
            m.name,
            cfg.max_k,
            assert_indices.len(),
            m.ffs.len(),
            cfg.solver
        ),
    );

    for k in 0..cfg.max_k {
        let k_t0 = std::time::Instant::now();
        if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            return Ok((ProveOutcome::Unknown { max_k: k }, Vec::new()));
        }
        // --- 1. Base case at step k ---
        let mut bc = smt2::StepCache::new(k);
        let base_step_smt = if k == 0 {
            smt2::encode_step_cached(m, k, true, None, &mut bc, None)
        } else {
            let prev_c = &mut base_caches[k - 1];
            smt2::encode_step_cached(m, k, false, Some(k - 1), &mut bc, Some(prev_c))
        };
        base.send(&base_step_smt)?;
        base.send(&smt2::encode_assumes_cached(m, k, &mut bc))?;

        // Bind each assertion failure to a named Bool literal inside the pushed frame so we can
        // identify the exact failing assertion in the SAT model via a single `(get-value ...)`.
        base.push()?;
        let mut base_fails = Vec::with_capacity(assert_indices.len());
        let mut base_fail_syms = Vec::with_capacity(assert_indices.len());
        let mut base_q_cache = bc.clone();
        for (ai, &idx) in assert_indices.iter().enumerate() {
            let (defs, fail) = smt2::encode_assert_failure_cached(m, idx, k, &mut base_q_cache);
            base.send(&defs)?;
            let sym = format!("bfail_{k}_{ai}");
            base.send(&format!("(declare-fun {sym} () Bool)\n(assert (= {sym} {fail}))\n"))?;
            base_fail_syms.push(sym);
            base_fails.push(fail);
        }
        let base_disj = disjunction(&base_fail_syms);
        base.send(&format!("(assert {base_disj})\n"))?;

        match base.check_sat()? {
            SatResult::Sat => {
                let failed = if assert_indices.len() == 1 {
                    m.properties[assert_indices[0]].name.clone()
                } else {
                    let vals = base.get_raw_values(&base_fail_syms)?;
                    assert_indices
                        .iter()
                        .zip(base_fail_syms.iter())
                        .find_map(|(&idx, sym)| {
                            vals.iter()
                                .find(|(k_name, v)| k_name == sym && v.trim() == "true")
                                .map(|_| m.properties[idx].name.clone())
                        })
                        .unwrap_or_else(|| m.properties[assert_indices[0]].name.clone())
                };
                let trace = base.extract_trace(m, k + 1)?;
                base.pop()?;
                return Ok((
                    ProveOutcome::Fail {
                        property: failed,
                        step: k,
                        trace,
                    },
                    Vec::new(),
                ));
            }
            SatResult::Unknown => {
                base.pop()?;
                return Ok((ProveOutcome::Unknown { max_k: k }, Vec::new()));
            }
            SatResult::Unsat => {
                base.pop()?;
                if k == 0 && base.check_sat()? == SatResult::Unsat {
                    return Ok((ProveOutcome::AssumptionsUnsat { step: 0 }, Vec::new()));
                }
                // Assertions hold at step k in base case; we can assume them to speed up later steps.
                base.send(&smt2::encode_asserts_hold_cached(m, k, &mut bc))?;
            }
        }
        base_caches.push(bc);

        if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            return Ok((ProveOutcome::Unknown { max_k: k }, Vec::new()));
        }

        // --- 2. Inductive step at step k ---
        // Unconstrained starting state at step 0 (no `apply_init`), except if `$initstate == 1`
        // at step 0, then actual initial-state FF and memory constraints apply.
        let mut ic = smt2::StepCache::new(k);
        let ind_step_smt = if k == 0 {
            smt2::encode_step_cached(m, k, false, None, &mut ic, None)
        } else {
            let prev_c = &mut ind_caches[k - 1];
            smt2::encode_step_cached(m, k, false, Some(k - 1), &mut ic, Some(prev_c))
        };
        ind.send(&ind_step_smt)?;
        if k == 0 {
            if let Some(isig) = init_sig {
                let isig_name = smt2::sig_name(isig, 0);
                let guard = format!("(= {isig_name} #b1)");
                for ff in &m.ffs {
                    if ff.signal != isig {
                        if let Some(init) = &ff.init {
                            let w = m.signal(ff.signal).width;
                            let init_w = if init.width == w {
                                init.clone()
                            } else {
                                init.resize_zext(w)
                            };
                            ind.send(&format!(
                                "(assert (=> {guard} (= {} {})))\n",
                                smt2::sig_name(ff.signal, 0),
                                smt2::smt_const(&init_w)
                            ))?;
                        }
                    }
                }
                ind.send(&smt2::encode_mem_init_guarded(m, 0, &guard))?;
            }
        }
        ind.send(&smt2::encode_assumes_cached(m, k, &mut ic))?;

        // Simple-path / unique-state constraints (`--unique`): every shortest counterexample
        // from an arbitrary state to a bad state visits distinct states, so asserting
        // `state(k) != state(prev)` for all `prev < k` makes k-induction complete on finite-state systems!
        if unique_states && k > 0 && (!m.ffs.is_empty() || !m.memories.is_empty()) {
            for prev in 0..k {
                let mut diffs = Vec::with_capacity(m.ffs.len() + m.memories.len());
                for ff in &m.ffs {
                    diffs.push(format!(
                        "(distinct {} {})",
                        smt2::sig_name(ff.signal, k),
                        smt2::sig_name(ff.signal, prev)
                    ));
                }
                for mem in &m.memories {
                    diffs.push(format!(
                        "(distinct {} {})",
                        smt2::mem_name(mem.id, k),
                        smt2::mem_name(mem.id, prev)
                    ));
                }
                if !diffs.is_empty() {
                    let neq = disjunction(&diffs);
                    ind.send(&format!("(assert {neq})\n"))?;
                }
            }
        }

        // Check if any assertion can fail at step k given that assertions held at 0..k.
        ind.push()?;
        let mut ind_fails = Vec::with_capacity(assert_indices.len());
        let mut ind_q_cache = ic.clone();
        for &idx in &assert_indices {
            let (defs, fail) = smt2::encode_assert_failure_cached(m, idx, k, &mut ind_q_cache);
            ind.send(&defs)?;
            ind_fails.push(fail);
        }
        let ind_disj = disjunction(&ind_fails);
        ind.send(&format!("(assert {ind_disj})\n"))?;

        let ind_res = ind.check_sat()?;

        match ind_res {
            SatResult::Unsat => {
                ind.pop()?;
                // Final soundness check: if assumptions exist and k > 0, verify the base trace up to k
                // is still satisfiable (by monotonicity, SAT at k proves SAT for all 0..=k in O(1) check!).
                if k > 0
                    && m.properties.iter().any(|p| p.kind == PropertyKind::Assume)
                    && base.check_sat()? == SatResult::Unsat
                {
                    return Ok((ProveOutcome::AssumptionsUnsat { step: k }, Vec::new()));
                }
                vf_ir::log::verbose(
                    "kind",
                    format_args!(
                        "k={k}: base UNSAT, ind UNSAT -> PROVED ({:.1} ms)",
                        k_t0.elapsed().as_secs_f64() * 1000.0
                    ),
                );
                // Both base case (0..=k) and inductive step (k) succeeded -> UNBOUNDED PROOF!
                return Ok((ProveOutcome::Proved { k }, Vec::new()));
            }
            SatResult::Sat => {
                vf_ir::log::verbose(
                    "kind",
                    format_args!(
                        "k={k}: base UNSAT, ind SAT ({:.1} ms)",
                        k_t0.elapsed().as_secs_f64() * 1000.0
                    ),
                );
                if k + 1 == cfg.max_k {
                    let mut still_unproved = Vec::new();
                    for (&idx, fail) in assert_indices.iter().zip(ind_fails.iter()) {
                        if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                            ind.pop()?;
                            return Ok((ProveOutcome::Unknown { max_k: k }, Vec::new()));
                        }
                        ind.push()?;
                        ind.send(&format!("(assert {fail})\n"))?;
                        let r = ind.check_sat()?;
                        ind.pop()?;
                        if r != SatResult::Unsat {
                            still_unproved.push(idx);
                        }
                    }
                    ind.pop()?;
                    if still_unproved.is_empty() {
                        return Ok((ProveOutcome::Proved { k }, Vec::new()));
                    }
                    return Ok((ProveOutcome::Unknown { max_k: cfg.max_k }, still_unproved));
                }
                ind.pop()?;
                // Inductive hypothesis: assert that all assertions hold at step k before moving to k+1.
                ind.send(&smt2::encode_asserts_hold_cached(m, k, &mut ic))?;
            }
            SatResult::Unknown => {
                ind.pop()?;
                return Ok((ProveOutcome::Unknown { max_k: k }, Vec::new()));
            }
        }
        ind_caches.push(ic);
    }

    Ok((ProveOutcome::Unknown { max_k: cfg.max_k }, Vec::new()))
}

fn disjunction(clauses: &[String]) -> String {
    if clauses.len() == 1 {
        clauses[0].clone()
    } else {
        format!("(or {})", clauses.join(" "))
    }
}
