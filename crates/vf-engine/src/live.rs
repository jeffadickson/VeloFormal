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
                run_klive(m, cfg)
            {
                return Ok(out);
            }
            if let Ok(out @ (LiveOutcome::Proved { .. } | LiveOutcome::Fail { .. })) =
                run_l2s(m, cfg)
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
    let mut s = m.clone();
    let live_prop = m.properties[live_idx].clone();
    let fair_props: Vec<Property> = fair_indices.iter().map(|&i| m.properties[i].clone()).collect();
    // Retain only Assume properties; drop Assert/Cover/Live/Fair from safety reduction.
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

    // Live holds now iff `!en || cond`.
    let not_live_en = s.logic_not(live_prop.en);
    let live_now = s.logic_or(not_live_en, live_prop.cond);
    let saw_live_now = s.logic_and(e_saved, live_now);
    let e_saw_live = s.sig_expr(saw_live_reg);
    let next_saw_live = s.logic_or(e_saw_live, saw_live_now);
    s.ffs.push(Ff {
        signal: saw_live_reg,
        next: next_saw_live,
        init: Some(ConstBits::zero(1)),
        clock: None,
        async_reset: None,
    });

    // Shadow-latch every original FF when `trigger_save` fires, and check state equality.
    let orig_ffs = m.ffs.clone();
    let mut state_eq = one;
    for ff in &orig_ffs {
        let orig_sig = ff.signal;
        let orig_info = m.signal(orig_sig);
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

    // Track whether each fairness constraint was visited since the saved state.
    let mut all_fair_seen = one;
    for (fi, fp) in fair_props.iter().enumerate() {
        let f_reg = s.add_signal(format!("$l2s_fair_{fi}"), 1, false, SignalKind::Reg);
        s.signal_mut(f_reg).init = Some(ConstBits::zero(1));
        let e_freg = s.sig_expr(f_reg);
        let f_now = s.logic_and(fp.en, fp.cond);
        let f_in_loop = s.logic_and(e_saved, f_now);
        let f_seen = s.logic_or(e_freg, f_in_loop);
        s.ffs.push(Ff {
            signal: f_reg,
            next: f_seen,
            init: Some(ConstBits::zero(1)),
            clock: None,
            async_reset: None,
        });
        all_fair_seen = s.logic_and(all_fair_seen, f_seen);
    }

    // Bad state: lasso closed (`saved && state_eq`) while never seeing `live` and seeing all `fair`.
    let live_ever = s.logic_or(e_saw_live, saw_live_now);
    let never_live = s.logic_not(live_ever);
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
            ProveOutcome::Fail { .. } => {
                // Confirm concrete fair lasso via bounded live search for exact loop_start/loop_end.
                return run_live(m, cfg);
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

            // Fairness gating: if fairness constraints exist, increment only when all fair constraints hold.
            let mut inc_en = starve_now;
            for fp in &fair_props {
                let f_now = s.logic_and(fp.en, fp.cond);
                inc_en = s.logic_and(inc_en, f_now);
            }

            let inc_val = s.intern(cnt_w, ExprKind::Add(e_cnt, c_one));
            let not_sat = s.intern(1, ExprKind::Ule(e_cnt, c_bound));
            let do_inc = s.logic_and(inc_en, not_sat);
            let next_cnt = s.mux(do_inc, inc_val, e_cnt);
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
    solver.send(&smt2::encode_step(m, 0, true, None))?;
    solver.send(&smt2::encode_assumes(m, 0))?;

    for k in 1..=cfg.depth {
        solver.send(&smt2::encode_step(m, k, false, Some(k - 1)))?;
        solver.send(&smt2::encode_assumes(m, k))?;

        // Check if any liveness property has a fair lasso loop ending at step `k`
        // and looping back to some `l` in `0..k`.
        for &live_idx in &live_indices {
            for l in 0..k {
                solver.push()?;

                // 1. State equality: state(k) == state(l) for all FFs and memories.
                let mut eq_terms = Vec::new();
                for ff in &m.ffs {
                    // `$initstate` is 1 at 0 and 0 thereafter, so a loop back to 0 only makes
                    // sense if `$initstate` isn't a real state distinction; skip `$initstate`
                    // if l == 0? No: in Yosys, `$initstate` is a real state register, so loops
                    // can only close to states where `$initstate` matches (i.e. l >= 1 when `$initstate` exists).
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
                    let loop_cond = if eq_terms.len() == 1 {
                        eq_terms[0].clone()
                    } else {
                        format!("(and {})", eq_terms.join(" "))
                    };
                    solver.send(&format!("(assert {loop_cond})\n"))?;
                }

                // 2. Starvation: for every t in l..k, the live property is NOT satisfied (en && !cond).
                for t in l..k {
                    let (defs, fail) = smt2::encode_assert_failure(m, live_idx, t);
                    solver.send(&defs)?;
                    solver.send(&format!("(assert {fail})\n"))?;
                }

                // 3. Fairness: for every Fair property, it MUST hold at least once in l..k.
                for &fair_idx in &fair_indices {
                    let mut fair_hits = Vec::new();
                    for t in l..k {
                        let (defs, hit) = smt2::encode_cover_hit(m, fair_idx, t);
                        solver.send(&defs)?;
                        fair_hits.push(hit);
                    }
                    let disj = if fair_hits.len() == 1 {
                        fair_hits[0].clone()
                    } else {
                        format!("(or {})", fair_hits.join(" "))
                    };
                    solver.send(&format!("(assert {disj})\n"))?;
                }

                match solver.check_sat()? {
                    SatResult::Sat => {
                        let trace = solver.extract_trace(m, k + 1)?;
                        solver.pop()?;
                        return Ok(LiveOutcome::Fail {
                            property: m.properties[live_idx].name.clone(),
                            loop_start: l,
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
    }

    Ok(LiveOutcome::Pass { depth: cfg.depth })
}
