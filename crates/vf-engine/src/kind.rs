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
    match run_kinduction_inner(m, cfg, cancel.clone()) {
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

    for k in 0..cfg.max_k {
        if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            return Ok((ProveOutcome::Unknown { max_k: k }, Vec::new()));
        }
        // --- 1. Base case at step k ---
        base.send(&smt2::encode_step(m, k, k == 0, k.checked_sub(1)))?;
        base.send(&smt2::encode_assumes(m, k))?;

        base.push()?;
        let mut base_fails = Vec::with_capacity(assert_indices.len());
        for &idx in &assert_indices {
            let (defs, fail) = smt2::encode_assert_failure(m, idx, k);
            base.send(&defs)?;
            base_fails.push(fail);
        }
        let base_disj = disjunction(&base_fails);
        base.send(&format!("(assert {base_disj})\n"))?;

        match base.check_sat()? {
            SatResult::Sat => {
                let trace = base.extract_trace(m, k + 1)?;
                base.pop()?;
                let failed = find_failing_assertion(&mut base, m, &assert_indices, k)?;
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
                base.send(&smt2::encode_asserts_hold(m, k))?;
            }
        }

        if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            return Ok((ProveOutcome::Unknown { max_k: k }, Vec::new()));
        }

        // --- 2. Inductive step at step k ---
        // Unconstrained starting state at step 0 (no `apply_init`), except if `$initstate == 1`
        // at step 0, then actual initial-state FF constraints apply.
        ind.send(&smt2::encode_step(m, k, false, k.checked_sub(1)))?;
        if k == 0 {
            if let Some(isig) = init_sig {
                let isig_name = smt2::sig_name(isig, 0);
                for ff in &m.ffs {
                    if ff.signal != isig {
                        if let Some(init) = &ff.init {
                            ind.send(&format!(
                                "(assert (=> (= {isig_name} #b1) (= {} {})))\n",
                                smt2::sig_name(ff.signal, 0),
                                smt2::smt_const(init)
                            ))?;
                        }
                    }
                }
            }
        }
        ind.send(&smt2::encode_assumes(m, k))?;

        // Check if any assertion can fail at step k given that assertions held at 0..k.
        ind.push()?;
        let mut ind_fails = Vec::with_capacity(assert_indices.len());
        for &idx in &assert_indices {
            let (defs, fail) = smt2::encode_assert_failure(m, idx, k);
            ind.send(&defs)?;
            ind_fails.push(fail);
        }
        let ind_disj = disjunction(&ind_fails);
        ind.send(&format!("(assert {ind_disj})\n"))?;

        let ind_res = ind.check_sat()?;

        match ind_res {
            SatResult::Unsat => {
                ind.pop()?;
                // Both base case (0..=k) and inductive step (k) succeeded -> UNBOUNDED PROOF!
                return Ok((ProveOutcome::Proved { k }, Vec::new()));
            }
            SatResult::Sat => {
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
                ind.send(&smt2::encode_asserts_hold(m, k))?;
            }
            SatResult::Unknown => {
                ind.pop()?;
                return Ok((ProveOutcome::Unknown { max_k: k }, Vec::new()));
            }
        }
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

fn find_failing_assertion(
    solver: &mut SmtSolver,
    m: &Module,
    indices: &[usize],
    step: usize,
) -> Result<String> {
    for &idx in indices {
        solver.push()?;
        let (defs, fail) = smt2::encode_assert_failure(m, idx, step);
        solver.send(&defs)?;
        solver.send(&format!("(assert {fail})\n"))?;
        let sat = solver.check_sat()?;
        solver.pop()?;
        if sat == SatResult::Sat {
            return Ok(m.properties[idx].name.clone());
        }
    }
    Ok(m.properties[indices[0]].name.clone())
}
