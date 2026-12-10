use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use vf_engine::cover::{run_cover, CoverConfig};
use vf_engine::kind::{run_kinduction, ProveConfig, ProveOutcome};
use vf_ir::{ConstBits, ExprId, ExprKind, Ff, Module, Property, PropertyKind, SignalKind};

#[derive(Debug, Clone)]
pub struct FormalCovConfig {
    pub depth: usize,
    pub solver: String,
    /// Enabled coverage kinds: `"branch"`, `"toggle"`, `"fsm"` (empty = all).
    pub kinds: Vec<String>,
    pub max_goals: usize,
}

impl Default for FormalCovConfig {
    fn default() -> Self {
        Self {
            depth: 12,
            solver: "z3".to_string(),
            kinds: Vec::new(),
            max_goals: 64,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CovGoalStatus {
    Reachable { step: usize },
    Unreachable,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormalCovItem {
    pub name: String,
    pub kind: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub description: String,
    pub status: CovGoalStatus,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KindSummary {
    pub reachable: usize,
    pub unreachable: usize,
    pub unknown: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormalCovReport {
    pub module_name: String,
    pub total: usize,
    pub reachable: usize,
    pub unreachable: usize,
    pub unknown: usize,
    pub coverage_pct: f64,
    pub by_kind: BTreeMap<String, KindSummary>,
    pub items: Vec<FormalCovItem>,
}

fn kind_enabled(cfg: &FormalCovConfig, kind: &str) -> bool {
    if cfg.kinds.is_empty() {
        return true;
    }
    cfg.kinds
        .iter()
        .any(|k| k.eq_ignore_ascii_case(kind) || k.eq_ignore_ascii_case("all"))
}

struct GoalMeta {
    prop_name: String,
    kind: &'static str,
    target: String,
    source: Option<String>,
    description: String,
    cond: ExprId,
}

/// Structural RTL Formal Coverage App (JasperGold / Questa Formal Coverage equivalent):
/// - **Branch coverage**: checks formal reachability of every RTL `Mux` (`if`/`else`/`case`) branch.
/// - **Toggle coverage**: checks `0->1` and `1->0` formal reachability for non-internal signals.
/// - **FSM coverage**: checks formal reachability of constant states compared against state registers.
/// Goals unreached within `depth` are proved dead (`Unreachable`) via k-induction when possible.
pub fn run_formal_coverage(base: &Module, cfg: &FormalCovConfig) -> Result<FormalCovReport> {
    let mut work = base.clone();
    // Retain only assumptions; replace existing covers/asserts with coverage goals.
    work.properties.retain(|p| p.kind == PropertyKind::Assume);

    let one = work.c_bool(true);
    let mut goals: Vec<GoalMeta> = Vec::new();
    let mut seen_conds: HashSet<ExprId> = HashSet::new();

    // 1. Branch coverage from RTL Mux conditions.
    if kind_enabled(cfg, "branch") {
        let orig_expr_len = work.exprs.len();
        for idx in 0..orig_expr_len {
            if goals.len() >= cfg.max_goals {
                break;
            }
            if let ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } = work.exprs[idx].kind
            {
                if then_val == else_val || !seen_conds.insert(cond) {
                    continue;
                }
                let src = work.expr_source(ExprId(idx)).map(String::from);
                let cond_str = vf_ir::fmt::fmt_expr(&work, cond);
                let short = if cond_str.len() > 40 {
                    format!("{}...", &cond_str[..37])
                } else {
                    cond_str
                };
                let cond_b = work.to_bool(cond);
                let not_cond_b = work.logic_not(cond_b);

                let name_t = format!("cov_branch_then_{idx}");
                work.properties.push(Property {
                    name: name_t.clone(),
                    kind: PropertyKind::Cover,
                    cond: cond_b,
                    en: one,
                    source: src.clone(),
                });
                goals.push(GoalMeta {
                    prop_name: name_t,
                    kind: "branch",
                    target: format!("expr#{idx}"),
                    source: src.clone(),
                    description: format!("branch `{short}` == 1 (taken)"),
                    cond: cond_b,
                });

                if goals.len() < cfg.max_goals {
                    let name_f = format!("cov_branch_else_{idx}");
                    work.properties.push(Property {
                        name: name_f.clone(),
                        kind: PropertyKind::Cover,
                        cond: not_cond_b,
                        en: one,
                        source: src.clone(),
                    });
                    goals.push(GoalMeta {
                        prop_name: name_f,
                        kind: "branch",
                        target: format!("expr#{idx}"),
                        source: src,
                        description: format!("branch `{short}` == 0 (not taken)"),
                        cond: not_cond_b,
                    });
                }
            }
        }
    }

    // 2. Toggle coverage (`0->1` and `1->0`) on non-internal Reg/Output signals.
    if kind_enabled(cfg, "toggle") {
        let init_flag = work.add_signal("$fcov_has_prev", 1, false, SignalKind::Reg);
        work.signal_mut(init_flag).init = Some(ConstBits::zero(1));
        work.ffs.push(Ff {
            signal: init_flag,
            next: one,
            init: Some(ConstBits::zero(1)),
            clock: None,
            async_reset: None,
        });
        let e_has_prev = work.sig_expr(init_flag);

        let sigs: Vec<_> = base
            .signals
            .iter()
            .filter(|s| {
                !s.name.starts_with('$')
                    && !s.is_clock
                    && matches!(s.kind, SignalKind::Reg | SignalKind::Output)
            })
            .cloned()
            .collect();

        for s in sigs {
            if goals.len() >= cfg.max_goals {
                break;
            }
            let src = work.signal_source(s.id).map(String::from);
            let prev_sig = work.add_signal(
                format!("$fcov_prev_{}", s.name),
                s.width,
                s.signed,
                SignalKind::Reg,
            );
            work.signal_mut(prev_sig).init = s.init.clone().or_else(|| Some(ConstBits::zero(s.width)));
            let cur_e = work.sig_expr(s.id);
            let prev_e = work.sig_expr(prev_sig);
            work.ffs.push(Ff {
                signal: prev_sig,
                next: cur_e,
                init: s.init.clone().or_else(|| Some(ConstBits::zero(s.width))),
                clock: None,
                async_reset: None,
            });

            let zero = work.c_u64(s.width, 0);
            let cur_nz = work.intern(1, ExprKind::Ne(cur_e, zero));
            let prev_z = work.eq(prev_e, zero, false);
            let cur_z = work.eq(cur_e, zero, false);
            let prev_nz = work.intern(1, ExprKind::Ne(prev_e, zero));

            let rise_raw = work.logic_and(prev_z, cur_nz);
            let rise = work.logic_and(e_has_prev, rise_raw);
            let fall_raw = work.logic_and(prev_nz, cur_z);
            let fall = work.logic_and(e_has_prev, fall_raw);

            let name_r = format!("cov_toggle_rise_{}", s.name);
            work.properties.push(Property {
                name: name_r.clone(),
                kind: PropertyKind::Cover,
                cond: rise,
                en: one,
                source: src.clone(),
            });
            goals.push(GoalMeta {
                prop_name: name_r,
                kind: "toggle",
                target: s.name.clone(),
                source: src.clone(),
                description: format!("signal `{}` toggle 0 -> non-zero", s.name),
                cond: rise,
            });

            if goals.len() < cfg.max_goals {
                let name_f = format!("cov_toggle_fall_{}", s.name);
                work.properties.push(Property {
                    name: name_f.clone(),
                    kind: PropertyKind::Cover,
                    cond: fall,
                    en: one,
                    source: src.clone(),
                });
                goals.push(GoalMeta {
                    prop_name: name_f,
                    kind: "toggle",
                    target: s.name.clone(),
                    source: src,
                    description: format!("signal `{}` toggle non-zero -> 0", s.name),
                    cond: fall,
                });
            }
        }
    }

    // 3. FSM state reachability coverage: detect Reg signals compared to constant states.
    if kind_enabled(cfg, "fsm") {
        let mut fsm_states: BTreeMap<usize, Vec<ConstBits>> = BTreeMap::new();
        for node in &base.exprs {
            if let ExprKind::Eq(a, b) = node.kind {
                let pair = match (&base.exprs[a.0].kind, &base.exprs[b.0].kind) {
                    (ExprKind::Signal(sid), ExprKind::Const(c)) => Some((*sid, c.clone())),
                    (ExprKind::Const(c), ExprKind::Signal(sid)) => Some((*sid, c.clone())),
                    _ => None,
                };
                if let Some((sid, c)) = pair {
                    let s = base.signal(sid);
                    if s.kind == SignalKind::Reg && !s.name.starts_with('$') && s.width >= 2 && s.width <= 8 {
                        let entry = fsm_states.entry(sid.0).or_default();
                        if !entry.contains(&c) {
                            entry.push(c);
                        }
                    }
                }
            }
        }
        for (sid_idx, states) in fsm_states {
            if states.len() < 2 {
                continue;
            }
            let sid = vf_ir::SignalId(sid_idx);
            let sname = work.signal(sid).name.clone();
            let src = work.signal_source(sid).map(String::from);
            let e_sig = work.sig_expr(sid);
            for st in states {
                if goals.len() >= cfg.max_goals {
                    break;
                }
                let c_e = work.c_bits(st.clone());
                let eq = work.eq(e_sig, c_e, false);
                let val_str = st
                    .to_u64()
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| format!("{}'b{}", st.width, st.bits));
                let name_st = format!("cov_fsm_{sname}_{val_str}");
                work.properties.push(Property {
                    name: name_st.clone(),
                    kind: PropertyKind::Cover,
                    cond: eq,
                    en: one,
                    source: src.clone(),
                });
                goals.push(GoalMeta {
                    prop_name: name_st,
                    kind: "fsm",
                    target: sname.clone(),
                    source: src.clone(),
                    description: format!("FSM `{sname}` reaches state {val_str}"),
                    cond: eq,
                });
            }
        }
    }

    // Evaluate all coverage goals via incremental `run_cover`.
    let cover_results = run_cover(
        &work,
        &CoverConfig {
            depth: cfg.depth,
            solver: cfg.solver.clone(),
            append: 0,
        },
    )?;

    let mut items = Vec::with_capacity(goals.len());
    let mut reachable = 0usize;
    let mut unreachable = 0usize;
    let mut unknown = 0usize;
    let mut by_kind: BTreeMap<String, KindSummary> = BTreeMap::new();

    for (goal, cres) in goals.into_iter().zip(cover_results.into_iter()) {
        let (status, detail) = match cres.reached {
            Some((step, _)) => {
                reachable += 1;
                (
                    CovGoalStatus::Reachable { step },
                    format!("reached at cycle {step}"),
                )
            }
            None => {
                // Attempt unbounded unreachability proof (`assert !goal`) via COI-pruned k-induction.
                let mut unreach_mod = work.clone();
                unreach_mod.properties.retain(|p| p.kind == PropertyKind::Assume);
                let not_goal = unreach_mod.logic_not(goal.cond);
                unreach_mod.properties.push(Property {
                    name: format!("dead_{}", goal.prop_name),
                    kind: PropertyKind::Assert,
                    cond: not_goal,
                    en: one,
                    source: goal.source.clone(),
                });
                vf_ir::passes::coi_prune(&mut unreach_mod);
                match run_kinduction(
                    &unreach_mod,
                    &ProveConfig {
                        max_k: cfg.depth.min(6),
                        solver: cfg.solver.clone(),
                    },
                ) {
                    Ok(ProveOutcome::Proved { .. }) => {
                        unreachable += 1;
                        (
                            CovGoalStatus::Unreachable,
                            "provably unreachable (dead code / impossible condition)".to_string(),
                        )
                    }
                    Ok(ProveOutcome::Fail { step, .. }) => {
                        reachable += 1;
                        (
                            CovGoalStatus::Reachable { step },
                            format!("reached at cycle {step}"),
                        )
                    }
                    _ => {
                        unknown += 1;
                        (
                            CovGoalStatus::Unknown,
                            format!("not reached within {} cycles", cfg.depth),
                        )
                    }
                }
            }
        };

        let ks = by_kind
            .entry(goal.kind.to_string())
            .or_insert(KindSummary {
                reachable: 0,
                unreachable: 0,
                unknown: 0,
                total: 0,
            });
        ks.total += 1;
        match status {
            CovGoalStatus::Reachable { .. } => ks.reachable += 1,
            CovGoalStatus::Unreachable => ks.unreachable += 1,
            CovGoalStatus::Unknown => ks.unknown += 1,
        }

        items.push(FormalCovItem {
            name: goal.prop_name,
            kind: goal.kind.to_string(),
            target: goal.target,
            source: goal.source,
            description: goal.description,
            status,
            detail,
        });
    }

    let total = items.len();
    let coverage_pct = if total == 0 {
        100.0
    } else {
        (reachable as f64 / total as f64) * 100.0
    };

    Ok(FormalCovReport {
        module_name: base.name.clone(),
        total,
        reachable,
        unreachable,
        unknown,
        coverage_pct,
        by_kind,
        items,
    })
}
