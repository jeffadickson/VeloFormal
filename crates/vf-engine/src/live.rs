use anyhow::Result;
use vf_ir::{ConstBits, ExprKind, Ff, Module, Property, PropertyKind, SignalKind};
use vf_smt::smt2;
use vf_smt::solver::{SatResult, SmtSolver, TraceFrame};

use crate::kind::ProveOutcome;
use crate::portfolio::{run_portfolio, PortfolioConfig};

#[derive(Debug, Clone)]
pub struct LiveConfig {
    pub depth: usize,
    pub solver: String,
}

impl Default for LiveConfig {
    fn default() -> Self {
        Self {
            depth: 20,
            solver: "z3".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum LiveOutcome {
    /// Unboundedly proved: NO fair infinite starving lasso exists of any length!
    Proved { engine: String, k: usize },
    /// No fair starving lasso loop found up to `depth`.
    Pass { depth: usize },
    /// Found a fair infinite lasso `0 -> ... -> loop_start -> ... -> loop_end (== loop_start)`
    /// on which the liveness property never holds inside `[loop_start..loop_end)`.
    Fail {
        property: String,
        loop_start: usize,
        loop_end: usize,
        trace: Vec<TraceFrame>,
    },
    Unknown { step: usize },
}

/// Dispatch liveness verification across engines:
/// - `"bmc"`: bounded Biere lasso-loop search (`run_live`)
/// - `"l2s"`: unbounded Biere Liveness-to-Safety reduction + safety portfolio
/// - `"klive"`: unbounded Claessen-Sörensson `k-liveness` + safety portfolio
/// - `"auto"`: try `klive` -> `l2s` -> fallback to bounded `bmc`
pub fn run_live_with_engine(m: &Module, cfg: &LiveConfig, engine: &str) -> Result<LiveOutcome> {
    match engine.to_ascii_lowercase().as_str() {
        "bmc" | "" => run_live(m, cfg),
        "l2s" => run_l2s(m, cfg),
        "klive" | "k-liveness" => run_klive(m, cfg),
        "auto" | "portfolio" => {
            if let Ok(out @ (LiveOutcome::Proved { .. } | LiveOutcome::Fail { .. })) =
                run_l2s(m, cfg)
            {
                return Ok(out);
            }
            if let Ok(out @ (LiveOutcome::Proved { .. } | LiveOutcome::Fail { .. })) =
                run_klive(m, cfg)
            {
                return Ok(out);
            }
            run_live(m, cfg)
        }
        _ => run_live(m, cfg),
    }
}

/// Biere Liveness-to-Safety (`l2s`) reduction for a single `Live` property under `Fair` constraints.
/// Transforms liveness into a safety module whose assertion fails iff a fair starving lasso closes.
pub fn build_l2s_module(m: &Module, live_idx: usize, fair_indices: &[usize]) -> Module {
    // First prune unrelated datapath FFs (e.g. Fibonacci `f`/`q` registers that don't affect
    // `live`, `fair`, or `assume`) BEFORE adding shadow latches and `state_eq`! Otherwise dead
    // datapath FFs get pulled into `state_eq` and blow up PDR/k-induction exponentially.
    let mut s = m.clone();
    let live_prop = m.properties[live_idx].clone();
    let fair_props: Vec<Property> = fair_indices.iter().map(|&i| m.properties[i].clone()).collect();
    s.properties.retain(|p| p.kind == PropertyKind::Assume);
    s.properties.push(live_prop.clone());
    for fp in &fair_props {
        s.properties.push(fp.clone());
    }
    vf_ir::passes::coi_prune(&mut s);
    // Drop live/fair after COI pruning; retain only Assume properties for the safety reduction.
    s.properties.retain(|p| p.kind == PropertyKind::Assume);

    let one = s.c_bool(true);
    let save_in = s.add_signal("$l2s_save", 1, false, SignalKind::AnySeq);
    let saved_reg = s.add_signal("$l2s_saved", 1, false, SignalKind::Reg);
    s.signal_mut(saved_reg).init = Some(ConstBits::zero(1));
    let saw_live_reg = s.add_signal("$l2s_saw_live", 1, false, SignalKind::Reg);
    s.signal_mut(saw_live_reg).init = Some(ConstBits::zero(1));

    let e_save = s.sig_expr(save_in);
    let e_saved = s.sig_expr(saved_reg);
    let e_not_saved = s.logic_not(e_saved);
    let trigger_save = s.logic_and(e_not_saved, e_save);
    let next_saved = s.logic_or(e_saved, e_save);
    s.ffs.push(Ff {
        signal: saved_reg,
        next: next_saved,
        init: Some(ConstBits::zero(1)),
        clock: None,
        async_reset: None,
    });

    // Biere l2s loop interval is `[l..k)`: `in_loop = e_saved || trigger_save` captures
    // cycles `l, l+1, ..., k-1`, and at loop-closure cycle `k` (`e_saved && state_eq`) we
    // check the registered `e_saw_live` and `e_freg` (strictly covering `[l..k)`, NOT cycle `k`!).
    let in_loop = s.logic_or(e_saved, trigger_save);

    // Live holds now iff `!en || cond`.
    let not_live_en = s.logic_not(live_prop.en);
    let live_now = s.logic_or(not_live_en, live_prop.cond);
    let saw_live_now = s.logic_and(in_loop, live_now);
    let e_saw_live = s.sig_expr(saw_live_reg);
    let next_saw_live = s.logic_or(e_saw_live, saw_live_now);
    s.ffs.push(Ff {
        signal: saw_live_reg,
        next: next_saw_live,
        init: Some(ConstBits::zero(1)),
        clock: None,
        async_reset: None,
    });

    // Shadow-latch every COI-relevant FF when `trigger_save` fires, and check state equality.
    let orig_ffs = s.ffs.clone();
    let mut state_eq = one;
    for ff in &orig_ffs {
        if ff.signal == saved_reg || ff.signal == saw_live_reg {
            continue;
        }
        let orig_sig = ff.signal;
        let orig_info = s.signal(orig_sig).clone();
        let sh_sig = s.add_signal(
            format!("$l2s_sh_{}", orig_info.name),
            orig_info.width,
            orig_info.signed,
            SignalKind::Reg,
        );
        s.signal_mut(sh_sig).init = Some(ConstBits::zero(orig_info.width));
        let e_orig = s.sig_expr(orig_sig);
        let e_sh = s.sig_expr(sh_sig);
        let next_sh = s.mux(trigger_save, e_orig, e_sh);
        s.ffs.push(Ff {
            signal: sh_sig,
            next: next_sh,
            init: Some(ConstBits::zero(orig_info.width)),
            clock: ff.clock,
            async_reset: None,
        });
        let eq_i = s.eq(e_orig, e_sh, false);
        state_eq = s.logic_and(state_eq, eq_i);
    }

    // Track whether each fairness constraint was visited during `[l..k)`.
    let mut all_fair_seen = one;
    for (fi, fp) in fair_props.iter().enumerate() {
        let f_reg = s.add_signal(format!("$l2s_fair_{fi}"), 1, false, SignalKind::Reg);
        s.signal_mut(f_reg).init = Some(ConstBits::zero(1));
        let e_freg = s.sig_expr(f_reg);
        let f_now = s.logic_and(fp.en, fp.cond);
        let f_in_loop = s.logic_and(in_loop, f_now);
        let f_seen = s.logic_or(e_freg, f_in_loop);
        s.ffs.push(Ff {
            signal: f_reg,
            next: f_seen,
            init: Some(ConstBits::zero(1)),
            clock: None,
            async_reset: None,
        });
        all_fair_seen = s.logic_and(all_fair_seen, e_freg);
    }

    // Bad state at cycle `k`: lasso closed (`e_saved && state_eq`) while never seeing `live`
    // in `[l..k)` (`!e_saw_live`) and seeing every `fair` in `[l..k)` (`all_fair_seen`).
    let never_live = s.logic_not(e_saw_live);
    let c1 = s.logic_and(e_saved, state_eq);
    let c2 = s.logic_and(c1, never_live);
    let bad = s.logic_and(c2, all_fair_seen);
    let safe = s.logic_not(bad);

    s.properties.push(Property {
        name: format!("l2s_{}", live_prop.name),
        kind: PropertyKind::Assert,
        cond: safe,
        en: one,
        source: live_prop.source,
    });
    s
}

/// Unbounded liveness proof via Biere Liveness-to-Safety (`l2s`) + safety portfolio.
pub fn run_l2s(m: &Module, cfg: &LiveConfig) -> Result<LiveOutcome> {
    let live_indices: Vec<usize> = m
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PropertyKind::Live)
        .map(|(i, _)| i)
        .collect();
    let fair_indices: Vec<usize> = m
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PropertyKind::Fair)
        .map(|(i, _)| i)
        .collect();

    if live_indices.is_empty() {
        return Ok(LiveOutcome::Proved {
            engine: "l2s".into(),
            k: 0,
        });
    }

    let mut max_k = 0usize;
    for &live_idx in &live_indices {
        let safety_mod = build_l2s_module(m, live_idx, &fair_indices);
        let pr = run_portfolio(
            &safety_mod,
            &PortfolioConfig {
                depth: cfg.depth,
                solver: cfg.solver.clone(),
                ..Default::default()
            },
        )?;
        match pr.outcome {
            ProveOutcome::Proved { k } => {
                max_k = max_k.max(k);
            }
            ProveOutcome::Fail { step, trace, .. } => {
                // Confirm concrete fair lasso via bounded live search up to at least `step.max(cfg.depth)`
                // so a deeper proven lasso from PDR is never silently downgraded to `Pass`!
                let confirm_cfg = LiveConfig {
                    depth: cfg.depth.max(step + 1),
                    solver: cfg.solver.clone(),
                };
                match run_live(m, &confirm_cfg)? {
                    fail @ LiveOutcome::Fail { .. } => return Ok(fail),
                    _ => {
                        return Ok(LiveOutcome::Fail {
                            property: m.properties[live_idx].name.clone(),
                            loop_start: 0,
                            loop_end: step,
                            trace,
                        });
                    }
                }
            }
            _ => return Ok(LiveOutcome::Unknown { step: cfg.depth }),
        }
    }

    Ok(LiveOutcome::Proved {
        engine: "l2s".into(),
        k: max_k,
    })
}

/// Unbounded liveness proof via Claessen & Sörensson `k-liveness`:
/// counts fair epochs in which `live` fails to hold; if `count <= k` is proved unboundedly
/// for some finite `k`, then `live` holds infinitely often on every fair trace.
pub fn run_klive(m: &Module, cfg: &LiveConfig) -> Result<LiveOutcome> {
    let live_indices: Vec<usize> = m
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PropertyKind::Live)
        .map(|(i, _)| i)
        .collect();
    let fair_indices: Vec<usize> = m
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PropertyKind::Fair)
        .map(|(i, _)| i)
        .collect();

    if live_indices.is_empty() {
        return Ok(LiveOutcome::Proved {
            engine: "klive".into(),
            k: 0,
        });
    }

    let max_bound = cfg.depth.min(8).max(1);
    let mut proved_k = 0usize;

    for &live_idx in &live_indices {
        let mut proved_this = false;
        for bound in 1..=max_bound {
            let mut s = m.clone();
            let live_prop = m.properties[live_idx].clone();
            let fair_props: Vec<Property> =
                fair_indices.iter().map(|&i| m.properties[i].clone()).collect();
            s.properties.retain(|p| p.kind == PropertyKind::Assume);

            let cnt_w = ((bound + 2) as u64)
                .next_power_of_two()
                .trailing_zeros()
                .max(2);
            let cnt_sig = s.add_signal("$klive_cnt", cnt_w, false, SignalKind::Reg);
            s.signal_mut(cnt_sig).init = Some(ConstBits::zero(cnt_w));
            let e_cnt = s.sig_expr(cnt_sig);
            let c_one = s.c_u64(cnt_w, 1);
            let c_bound = s.c_u64(cnt_w, bound as u64);
            let one = s.c_bool(true);

            // Starving now: `live.en && !live.cond`.
            let not_live_cond = s.logic_not(live_prop.cond);
            let starve_now = s.logic_and(live_prop.en, not_live_cond);

            // Sound fairness handling for k-liveness (Claessen & Sörensson):
            // Track which fairness constraints have been seen since the last epoch boundary (or reset
            // when `live` is satisfied). An epoch completes only once ALL fairness constraints have
            // been visited at least once during a contiguous starvation interval; never require all
            // fairness constraints to hold simultaneously on the exact same cycle!
            let not_starve = s.logic_not(starve_now);
            let inc_en = if fair_props.is_empty() {
                starve_now
            } else {
                let mut all_seen_now = one;
                let mut seen_sigs = Vec::with_capacity(fair_props.len());
                let mut fair_nows = Vec::with_capacity(fair_props.len());
                for (fi, fp) in fair_props.iter().enumerate() {
                    let f_now = s.logic_and(fp.en, fp.cond);
                    let f_sig = s.add_signal(
                        format!("$klive_fair_{fi}"),
                        1,
                        false,
                        SignalKind::Reg,
                    );
                    s.signal_mut(f_sig).init = Some(ConstBits::zero(1));
                    let e_f = s.sig_expr(f_sig);
                    let f_or_seen = s.logic_or(e_f, f_now);
                    all_seen_now = s.logic_and(all_seen_now, f_or_seen);
                    seen_sigs.push(f_sig);
                    fair_nows.push(f_now);
                }
                let epoch_done = s.logic_and(starve_now, all_seen_now);
                let zero1 = s.c_bool(false);
                let reset_seen = s.logic_or(not_starve, epoch_done);
                for (f_sig, f_now) in seen_sigs.into_iter().zip(fair_nows.into_iter()) {
                    let e_f = s.sig_expr(f_sig);
                    let next_seen = s.logic_or(e_f, f_now);
                    let next_f = s.mux(reset_seen, zero1, next_seen);
                    s.ffs.push(Ff {
                        signal: f_sig,
                        next: next_f,
                        init: Some(ConstBits::zero(1)),
                        clock: None,
                        async_reset: None,
                    });
                }
                epoch_done
            };

            let zero_cnt = s.c_u64(cnt_w, 0);
            let inc_val = s.intern(cnt_w, ExprKind::Add(e_cnt, c_one));
            let not_sat = s.intern(1, ExprKind::Ule(e_cnt, c_bound));
            let do_inc = s.logic_and(inc_en, not_sat);
            let stepped = s.mux(do_inc, inc_val, e_cnt);
            // Reset starvation counter whenever `live` holds so periodic liveness properties prove!
            let next_cnt = s.mux(not_starve, zero_cnt, stepped);
            s.ffs.push(Ff {
                signal: cnt_sig,
                next: next_cnt,
                init: Some(ConstBits::zero(cnt_w)),
                clock: None,
                async_reset: None,
            });

            // Assert `$klive_cnt <= bound`.
            let safe = s.intern(1, ExprKind::Ule(e_cnt, c_bound));
            s.properties.push(Property {
                name: format!("klive_{}_{bound}", live_prop.name),
                kind: PropertyKind::Assert,
                cond: safe,
                en: one,
                source: live_prop.source,
            });

            let pr = run_portfolio(
                &s,
                &PortfolioConfig {
                    depth: (bound + 4).min(cfg.depth),
                    solver: cfg.solver.clone(),
                    ..Default::default()
                },
            )?;
            if matches!(pr.outcome, ProveOutcome::Proved { .. }) {
                proved_k = proved_k.max(bound);
                proved_this = true;
                break;
            }
        }
        if !proved_this {
            // Check for a concrete starving lasso.
            return run_live(m, cfg);
        }
    }

    Ok(LiveOutcome::Proved {
        engine: "klive".into(),
        k: proved_k,
    })
}

/// SymbiYosys `mode live` liveness & fairness checker (Biere bounded lasso-loop encoding).
pub fn run_live(m: &Module, cfg: &LiveConfig) -> Result<LiveOutcome> {
    let live_indices: Vec<usize> = m
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PropertyKind::Live)
        .map(|(i, _)| i)
        .collect();
    let fair_indices: Vec<usize> = m
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PropertyKind::Fair)
        .map(|(i, _)| i)
        .collect();

    if live_indices.is_empty() {
        return Ok(LiveOutcome::Pass { depth: cfg.depth });
    }

    let mut solver = SmtSolver::spawn(&cfg.solver)?;
    solver.send(&smt2::header(m))?;

    // Step 0
    let mut step_caches: Vec<smt2::StepCache> = Vec::with_capacity(cfg.depth + 1);
    let mut c0 = smt2::StepCache::new(0);
    solver.send(&smt2::encode_step_cached(m, 0, true, None, &mut c0, None))?;
    solver.send(&smt2::encode_assumes_cached(m, 0, &mut c0))?;
    step_caches.push(c0);

    // Pre-emit live/fair step predicates incrementally and use Biere's O(depth) symbolic
    // loop-selector encoding (1 SMT query per (k, live_idx) instead of O(depth^2) queries!).
    let mut live_fails: Vec<Vec<String>> = vec![Vec::new(); live_indices.len()];
    let mut fair_hits: Vec<Vec<String>> = vec![Vec::new(); fair_indices.len()];

    for (li, &live_idx) in live_indices.iter().enumerate() {
        let (defs, fail) = smt2::encode_assert_failure_cached(m, live_idx, 0, &mut step_caches[0]);
        solver.send(&defs)?;
        live_fails[li].push(fail);
    }
    for (fi, &fair_idx) in fair_indices.iter().enumerate() {
        let (defs, hit) = smt2::encode_cover_hit_cached(m, fair_idx, 0, &mut step_caches[0]);
        solver.send(&defs)?;
        fair_hits[fi].push(hit);
    }

    for k in 1..=cfg.depth {
        let mut ck = smt2::StepCache::new(k);
        let step_smt = {
            let prev_c = &mut step_caches[k - 1];
            smt2::encode_step_cached(m, k, false, Some(k - 1), &mut ck, Some(prev_c))
        };
        solver.send(&step_smt)?;
        solver.send(&smt2::encode_assumes_cached(m, k, &mut ck))?;
        for (li, &live_idx) in live_indices.iter().enumerate() {
            let (defs, fail) = smt2::encode_assert_failure_cached(m, live_idx, k, &mut ck);
            solver.send(&defs)?;
            live_fails[li].push(fail);
        }
        for (fi, &fair_idx) in fair_indices.iter().enumerate() {
            let (defs, hit) = smt2::encode_cover_hit_cached(m, fair_idx, k, &mut ck);
            solver.send(&defs)?;
            fair_hits[fi].push(hit);
        }
        step_caches.push(ck);

        // Check if any liveness property has a fair lasso loop ending at step `k`
        // and looping back to some `l` in `0..k` using symbolic loop selectors `l_sel_{l}`
        // and suffix-in-loop indicators `in_l_{t}` (`in_l_{t} = l_sel_{t} || in_l_{t-1}`).
        for (li, &live_idx) in live_indices.iter().enumerate() {
            solver.push()?;
            let mut loop_any = Vec::with_capacity(k);
            for l in 0..k {
                let l_sel = format!("lsel_{li}_{k}_{l}");
                let in_l = format!("inl_{li}_{k}_{l}");
                solver.send(&format!("(declare-fun {l_sel} () Bool)\n"))?;
                solver.send(&format!("(declare-fun {in_l} () Bool)\n"))?;
                if l == 0 {
                    solver.send(&format!("(assert (= {in_l} {l_sel}))\n"))?;
                } else {
                    let prev_in = format!("inl_{li}_{k}_{}", l - 1);
                    solver.send(&format!("(assert (= {in_l} (or {l_sel} {prev_in})))\n"))?;
                }
                // State equality if `l_sel` is chosen: state(k) == state(l).
                let mut eq_terms = Vec::new();
                for ff in &m.ffs {
                    eq_terms.push(format!(
                        "(= {} {})",
                        smt2::sig_name(ff.signal, k),
                        smt2::sig_name(ff.signal, l)
                    ));
                }
                for mem in &m.memories {
                    eq_terms.push(format!(
                        "(= {} {})",
                        smt2::mem_name(mem.id, k),
                        smt2::mem_name(mem.id, l)
                    ));
                }
                if !eq_terms.is_empty() {
                    let eq_all = if eq_terms.len() == 1 {
                        eq_terms[0].clone()
                    } else {
                        format!("(and {})", eq_terms.join(" "))
                    };
                    solver.send(&format!("(assert (=> {l_sel} {eq_all}))\n"))?;
                }
                // Starvation throughout the loop: `in_l => live_fail(l)`.
                solver.send(&format!("(assert (=> {in_l} {}))\n", live_fails[li][l]))?;
                loop_any.push(l_sel);
            }
            // At least one loop start `l in 0..k` must be selected.
            let any_sel = if loop_any.len() == 1 {
                loop_any[0].clone()
            } else {
                format!("(or {})", loop_any.join(" "))
            };
            solver.send(&format!("(assert {any_sel})\n"))?;

            // Fairness: each Fair constraint must hold at some `t in l..k` (i.e. `in_l_{t} && fair(t)`).
            for (fi, _) in fair_indices.iter().enumerate() {
                let mut clauses = Vec::with_capacity(k);
                for t in 0..k {
                    let in_l = format!("inl_{li}_{k}_{t}");
                    clauses.push(format!("(and {in_l} {})", fair_hits[fi][t]));
                }
                let disj = if clauses.len() == 1 {
                    clauses[0].clone()
                } else {
                    format!("(or {})", clauses.join(" "))
                };
                solver.send(&format!("(assert {disj})\n"))?;
            }

            match solver.check_sat()? {
                SatResult::Sat => {
                    let vals = solver.get_raw_values(&loop_any)?;
                    let loop_start = loop_any
                        .iter()
                        .enumerate()
                        .find_map(|(l, name)| {
                            vals.iter()
                                .find(|(k_name, v)| k_name == name && v.trim() == "true")
                                .map(|_| l)
                        })
                        .unwrap_or(0);
                    let trace = solver.extract_trace(m, k + 1)?;
                    solver.pop()?;
                    return Ok(LiveOutcome::Fail {
                        property: m.properties[live_idx].name.clone(),
                        loop_start,
                        loop_end: k,
                        trace,
                    });
                }
                SatResult::Unknown => {
                    solver.pop()?;
                    return Ok(LiveOutcome::Unknown { step: k });
                }
                SatResult::Unsat => {
                    solver.pop()?;
                }
            }
        }
    }

    Ok(LiveOutcome::Pass { depth: cfg.depth })
}
