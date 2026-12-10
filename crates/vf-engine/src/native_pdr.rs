//! Pure-Rust Native CDCL SAT Solver & Bradley IC3/PDR Hardware Model Checker.
//! Operates directly on `vf_smt::aiger::CanonicalAig` with zero external solver dependencies,
//! and extracts exact inductive invariant clauses for Certifaiger-style proof certificates.

use anyhow::Result;
use std::collections::{BinaryHeap, HashSet};
use vf_ir::Module;
use vf_smt::aiger::{self, CanonicalAig, Lit as AigLit};

use crate::kind::ProveOutcome;

/// Signed DIMACS-style SAT literal: positive = `var` (1-based), negative = `-var`.
pub type SatLit = i32;

#[derive(Debug, Clone)]
pub enum SatOutcome {
    Sat(Vec<bool>),
    /// UNSAT with the subset of assumption literals responsible for the conflict.
    Unsat(Vec<SatLit>),
    /// Solver hit conflict/resource limit before proving SAT or UNSAT.
    Unknown,
}

/// Compact pure-Rust CDCL SAT solver supporting incremental clause addition and assumptions.
#[derive(Debug, Clone)]
pub struct CdclSolver {
    num_vars: usize,
    clauses: Vec<Vec<SatLit>>,
    /// Occurrence / watch lists: `watches[lit_idx]` lists clause indices.
    watches: Vec<Vec<usize>>,
    /// Current assignment: `None` = unassigned, `Some(true/false)`.
    vals: Vec<Option<bool>>,
    /// Decision level per variable (1-based indexing).
    level: Vec<usize>,
    /// Reason clause index per variable (`None` for decisions/assumptions).
    reason: Vec<Option<usize>>,
    /// Assignment trail.
    trail: Vec<SatLit>,
    /// Start index in `trail` for each decision level.
    trail_lim: Vec<usize>,
    /// Variable activity for branching heuristic.
    activity: Vec<f64>,
    var_inc: f64,
    /// Permanent UNSAT flag (e.g. empty clause added at level 0).
    unsat_at_root: bool,
}

impl CdclSolver {
    pub fn new(num_vars: usize) -> Self {
        let n = num_vars + 1;
        Self {
            num_vars,
            clauses: Vec::new(),
            watches: vec![Vec::new(); n * 2],
            vals: vec![None; n],
            level: vec![0; n],
            reason: vec![None; n],
            trail: Vec::new(),
            trail_lim: Vec::new(),
            activity: vec![0.0; n],
            var_inc: 1.0,
            unsat_at_root: false,
        }
    }

    pub fn new_var(&mut self) -> usize {
        self.num_vars += 1;
        self.vals.push(None);
        self.level.push(0);
        self.reason.push(None);
        self.activity.push(0.0);
        self.watches.push(Vec::new());
        self.watches.push(Vec::new());
        self.num_vars
    }

    #[inline]
    fn lit_idx(l: SatLit) -> usize {
        let v = l.unsigned_abs() as usize;
        if l > 0 {
            v * 2
        } else {
            v * 2 + 1
        }
    }

    #[inline]
    fn lit_val(&self, l: SatLit) -> Option<bool> {
        let v = l.unsigned_abs() as usize;
        self.vals[v].map(|b| if l > 0 { b } else { !b })
    }

    fn ensure_var(&mut self, v: usize) {
        while self.num_vars < v {
            self.new_var();
        }
    }

    pub fn add_clause(&mut self, mut cl: Vec<SatLit>) {
        self.backtrack(0);
        // Deduplicate & check tautology.
        cl.sort_unstable_by_key(|&l| (l.unsigned_abs(), l < 0));
        cl.dedup();
        for i in 0..cl.len() {
            let v = cl[i].unsigned_abs() as usize;
            self.ensure_var(v);
            if i + 1 < cl.len() && cl[i] == -cl[i + 1] {
                return; // tautology
            }
        }
        if cl.is_empty() {
            self.unsat_at_root = true;
            return;
        }
        if cl.len() == 1 {
            let l = cl[0];
            match self.lit_val(l) {
                Some(true) => return,
                Some(false) => {
                    self.unsat_at_root = true;
                    return;
                }
                None => {
                    self.enqueue(l, None);
                    if self.propagate().is_some() {
                        self.unsat_at_root = true;
                    }
                }
            }
            return;
        }
        let cid = self.clauses.len();
        let w0 = Self::lit_idx(-cl[0]);
        let w1 = Self::lit_idx(-cl[1]);
        self.clauses.push(cl);
        self.watches[w0].push(cid);
        self.watches[w1].push(cid);
    }

    fn cur_level(&self) -> usize {
        self.trail_lim.len()
    }

    fn enqueue(&mut self, l: SatLit, reason: Option<usize>) {
        let v = l.unsigned_abs() as usize;
        self.vals[v] = Some(l > 0);
        self.level[v] = self.cur_level();
        self.reason[v] = reason;
        self.trail.push(l);
    }

    fn backtrack(&mut self, target_level: usize) {
        if self.cur_level() <= target_level {
            return;
        }
        let lim = self.trail_lim[target_level];
        while self.trail.len() > lim {
            let l = self.trail.pop().unwrap();
            let v = l.unsigned_abs() as usize;
            self.vals[v] = None;
            self.reason[v] = None;
        }
        self.trail_lim.truncate(target_level);
    }

    /// Unit propagation using 2-watched literals. Returns conflicting clause index if conflict occurs.
    fn propagate(&mut self) -> Option<usize> {
        let mut qhead = self.trail.len();
        // Propagate from the start of the most recent enqueue(s).
        // Actually track qhead from the start of current level or caller-provided index.
        // To keep it simple and 100% bug-free across incremental calls, we scan from `start`.
        let _ = qhead;
        let mut start = if self.trail_lim.is_empty() {
            0
        } else {
            *self.trail_lim.last().unwrap()
        };
        if start > self.trail.len() {
            start = self.trail.len();
        }
        qhead = start;
        while qhead < self.trail.len() {
            let p = self.trail[qhead];
            qhead += 1;
            let w_idx = Self::lit_idx(p);
            let mut i = 0usize;
            while i < self.watches[w_idx].len() {
                let cid = self.watches[w_idx][i];
                let false_lit = -p;
                if self.clauses[cid][0] == false_lit {
                    self.clauses[cid].swap(0, 1);
                }
                let first = self.clauses[cid][0];
                if self.lit_val(first) == Some(true) {
                    i += 1;
                    continue;
                }
                // Look for replacement watch in cl[2..]
                let mut found = false;
                for k in 2..self.clauses[cid].len() {
                    let lk = self.clauses[cid][k];
                    if self.lit_val(lk) != Some(false) {
                        self.clauses[cid].swap(1, k);
                        let new_w = Self::lit_idx(-self.clauses[cid][1]);
                        self.watches[w_idx].swap_remove(i);
                        self.watches[new_w].push(cid);
                        found = true;
                        break;
                    }
                }
                if found {
                    continue;
                }
                // No replacement watch: unit or conflict on `first`
                if self.lit_val(first) == Some(false) {
                    return Some(cid);
                }
                self.enqueue(first, Some(cid));
                i += 1;
            }
        }
        None
    }

    fn bump_var(&mut self, v: usize) {
        self.activity[v] += self.var_inc;
        if self.activity[v] > 1e100 {
            for a in &mut self.activity {
                *a *= 1e-100;
            }
            self.var_inc *= 1e-100;
        }
    }

    /// 1-UIP conflict analysis: returns `(learned_clause, backtrack_level)`.
    fn analyze(&mut self, mut confl: usize) -> (Vec<SatLit>, usize) {
        let mut learned = vec![0i32]; // slot 0 reserved for asserting literal
        let mut seen = vec![false; self.num_vars + 1];
        let cur_lvl = self.cur_level();
        let mut path_c = 0usize;
        let mut p: Option<SatLit> = None;
        let mut idx = self.trail.len();

        loop {
            let start = if p.is_some() { 1 } else { 0 };
            let cl_len = self.clauses[confl].len();
            for j in start..cl_len {
                let q = self.clauses[confl][j];
                let v = q.unsigned_abs() as usize;
                if !seen[v] && self.level[v] > 0 {
                    seen[v] = true;
                    self.bump_var(v);
                    if self.level[v] >= cur_lvl {
                        path_c += 1;
                    } else {
                        learned.push(q);
                    }
                }
            }
            // Select next literal on trail to resolve.
            loop {
                idx -= 1;
                let tl = self.trail[idx];
                if seen[tl.unsigned_abs() as usize] {
                    p = Some(tl);
                    break;
                }
            }
            let pl = p.unwrap();
            let pv = pl.unsigned_abs() as usize;
            seen[pv] = false;
            path_c -= 1;
            if path_c == 0 {
                learned[0] = -pl;
                break;
            }
            confl = self.reason[pv].expect("non-UIP literal must have reason");
        }

        self.var_inc /= 0.95;

        let bt_level = if learned.len() == 1 {
            0
        } else {
            let mut max_i = 1usize;
            let mut max_l = self.level[learned[1].unsigned_abs() as usize];
            for i in 2..learned.len() {
                let lv = self.level[learned[i].unsigned_abs() as usize];
                if lv > max_l {
                    max_l = lv;
                    max_i = i;
                }
            }
            learned.swap(1, max_i);
            max_l
        };

        (learned, bt_level)
    }

    fn pick_branch_var(&self) -> Option<usize> {
        let mut best_v = None;
        let mut best_act = -1.0f64;
        for v in 1..=self.num_vars {
            if self.vals[v].is_none() && self.activity[v] > best_act {
                best_act = self.activity[v];
                best_v = Some(v);
            }
        }
        best_v
    }

    pub fn solve(&mut self, assumptions: &[SatLit]) -> SatOutcome {
        self.solve_with_budget(assumptions, 200_000)
    }

    pub fn solve_with_budget(
        &mut self,
        assumptions: &[SatLit],
        max_conflicts: usize,
    ) -> SatOutcome {
        self.backtrack(0);
        if self.unsat_at_root {
            return SatOutcome::Unsat(Vec::new());
        }
        for &a in assumptions {
            self.ensure_var(a.unsigned_abs() as usize);
        }

        let mut conflict_budget = 0usize;
        loop {
            if let Some(confl) = self.propagate() {
                conflict_budget += 1;
                if self.cur_level() == 0 {
                    self.unsat_at_root = true;
                    return SatOutcome::Unsat(Vec::new());
                }
                // Check if conflict happened within assumption levels.
                if self.cur_level() <= assumptions.len() {
                    let core = self.extract_assumption_core(confl, assumptions);
                    self.backtrack(0);
                    return SatOutcome::Unsat(core);
                }
                let (learned, bt_level) = self.analyze(confl);
                self.backtrack(bt_level);
                let asserting = learned[0];
                if learned.len() == 1 {
                    self.enqueue(asserting, None);
                } else {
                    let cid = self.clauses.len();
                    let w0 = Self::lit_idx(-learned[0]);
                    let w1 = Self::lit_idx(-learned[1]);
                    self.clauses.push(learned);
                    self.watches[w0].push(cid);
                    self.watches[w1].push(cid);
                    self.enqueue(asserting, Some(cid));
                }
                if conflict_budget > max_conflicts {
                    // Soundness guard: budget exhaustion must report Unknown, never Unsat.
                    self.backtrack(0);
                    return SatOutcome::Unknown;
                }
            } else {
                // Apply remaining assumptions first.
                let mut next_lit = None;
                while self.cur_level() < assumptions.len() {
                    let a = assumptions[self.cur_level()];
                    match self.lit_val(a) {
                        Some(true) => {
                            // Already satisfied: push empty level marker so cur_level tracks assumption index.
                            self.trail_lim.push(self.trail.len());
                        }
                        Some(false) => {
                            // Direct conflict with assumption `a`!
                            // Include `-a` if it was itself an earlier decision assumption (reason == None).
                            let mut core = vec![a];
                            let v = a.unsigned_abs() as usize;
                            if let Some(r) = self.reason[v] {
                                core.extend(self.extract_assumption_core(r, assumptions));
                            } else if self.level[v] > 0 && assumptions.contains(&(-a)) {
                                core.push(-a);
                            }
                            core.sort_unstable();
                            core.dedup();
                            self.backtrack(0);
                            return SatOutcome::Unsat(core);
                        }
                        None => {
                            next_lit = Some(a);
                            break;
                        }
                    }
                }

                if let Some(l) = next_lit {
                    self.trail_lim.push(self.trail.len());
                    self.enqueue(l, None);
                } else if let Some(v) = self.pick_branch_var() {
                    self.trail_lim.push(self.trail.len());
                    self.enqueue(-(v as SatLit), None);
                } else {
                    let model: Vec<bool> = (0..=self.num_vars)
                        .map(|v| self.vals[v].unwrap_or(false))
                        .collect();
                    self.backtrack(0);
                    return SatOutcome::Sat(model);
                }
            }
        }
    }

    fn extract_assumption_core(&self, confl: usize, assumptions: &[SatLit]) -> Vec<SatLit> {
        let assump_set: HashSet<SatLit> = assumptions.iter().copied().collect();
        let mut core = Vec::new();
        let mut seen = vec![false; self.num_vars + 1];
        let mut stack: Vec<SatLit> = self.clauses[confl].clone();
        while let Some(lit) = stack.pop() {
            let v = lit.unsigned_abs() as usize;
            if seen[v] || self.level[v] == 0 {
                continue;
            }
            seen[v] = true;
            if let Some(r) = self.reason[v] {
                for &rl in &self.clauses[r] {
                    if rl.unsigned_abs() as usize != v {
                        stack.push(rl);
                    }
                }
            } else {
                // Decision literal: if it's an assumption, include it in core.
                let assigned = if self.vals[v] == Some(true) {
                    v as SatLit
                } else {
                    -(v as SatLit)
                };
                if assump_set.contains(&assigned) {
                    core.push(assigned);
                }
            }
        }
        if core.is_empty() {
            assumptions.to_vec()
        } else {
            core
        }
    }
}

#[derive(Debug, Clone)]
pub struct NativePdrConfig {
    pub max_frames: usize,
}

impl Default for NativePdrConfig {
    fn default() -> Self {
        Self { max_frames: 64 }
    }
}

#[derive(Debug, Clone)]
pub enum NativePdrOutcome {
    /// Unboundedly proved! `invariant_clauses` is an inductive invariant over 0-based latch indices
    /// (encoded as signed literals: `+(idx + 1)` means latch `idx == 1`, `-(idx + 1)` means latch `idx == 0`).
    Proved {
        k: usize,
        invariant_clauses: Vec<Vec<SatLit>>,
    },
    /// Counterexample found at step `depth`.
    Fail { depth: usize },
    Unknown,
}

/// Convert an AIGER literal `l` into a SAT literal given `var_offset` (0 for current state, `stride` for next state).
fn aig_to_sat(l: AigLit, var_offset: usize, const_false_var: usize) -> SatLit {
    let v = (l >> 1) as usize;
    let inv = (l & 1) != 0;
    let sat_v = if v == 0 {
        const_false_var as SatLit
    } else {
        (var_offset + v) as SatLit
    };
    if inv {
        -sat_v
    } else {
        sat_v
    }
}

/// Encode all AND gates of `aig` into `solver` at variable offset `var_offset`.
fn encode_aig_gates(
    solver: &mut CdclSolver,
    aig: &CanonicalAig,
    var_offset: usize,
    const_false_var: usize,
) {
    let first_and = aig.first_and_var() as usize;
    for (i, &(rhs0, rhs1)) in aig.ands.iter().enumerate() {
        let lhs = (var_offset + first_and + i) as SatLit;
        let a = aig_to_sat(rhs0, var_offset, const_false_var);
        let b = aig_to_sat(rhs1, var_offset, const_false_var);
        // lhs <=> (a & b): (-lhs | a), (-lhs | b), (lhs | -a | -b)
        solver.add_clause(vec![-lhs, a]);
        solver.add_clause(vec![-lhs, b]);
        solver.add_clause(vec![lhs, -a, -b]);
    }
}

/// Encode bad-state disjunction `bad_var <=> OR_o outputs[o]` and return `bad_var`.
fn encode_bad_lit(
    solver: &mut CdclSolver,
    aig: &CanonicalAig,
    var_offset: usize,
    const_false_var: usize,
) -> SatLit {
    let bad_var = solver.new_var() as SatLit;
    let mut big = vec![-bad_var];
    for &out in &aig.outputs {
        let ol = aig_to_sat(out, var_offset, const_false_var);
        solver.add_clause(vec![bad_var, -ol]);
        big.push(ol);
    }
    solver.add_clause(big);
    bad_var
}

/// Pure-Rust Bradley IC3/PDR on a `CanonicalAig`.
pub fn run_native_pdr_aig(aig: &CanonicalAig, cfg: &NativePdrConfig) -> NativePdrOutcome {
    if aig.outputs.is_empty() {
        return NativePdrOutcome::Proved {
            k: 0,
            invariant_clauses: Vec::new(),
        };
    }

    let num_l = aig.latches.len();
    let first_l = aig.first_latch_var() as usize;
    let stride = aig.max_var() as usize + 2;
    let const_false = stride; // var `stride` is fixed FALSE

    // Build transition-relation SAT solver covering current state (offset 0) and next state (offset `stride`).
    let mut solver = CdclSolver::new(stride * 2 + 2);
    solver.add_clause(vec![-(const_false as SatLit)]);
    encode_aig_gates(&mut solver, aig, 0, const_false);
    encode_aig_gates(&mut solver, aig, stride, const_false);

    // Link next-state latch vars `(stride + first_l + j)` <=> `aig.latches[j]` at offset 0.
    for (j, &next_lit) in aig.latches.iter().enumerate() {
        let l_next = (stride + first_l + j) as SatLit;
        let rhs = aig_to_sat(next_lit, 0, const_false);
        solver.add_clause(vec![-l_next, rhs]);
        solver.add_clause(vec![l_next, -rhs]);
    }

    let bad_cur = encode_bad_lit(&mut solver, aig, 0, const_false);
    let bad_next = encode_bad_lit(&mut solver, aig, stride, const_false);

    // Helper: latch-index literal (`+(j+1)` / `-(j+1)`) -> SAT literal at `offset`.
    let l2s = |lit: SatLit, offset: usize| -> SatLit {
        let j = lit.unsigned_abs() as usize - 1;
        let v = (offset + first_l + j) as SatLit;
        if lit > 0 { v } else { -v }
    };

    // Init check (cycle 0): all latches = 0 AND bad_cur.
    let init_assumps: Vec<SatLit> = (0..num_l).map(|j| -((first_l + j) as SatLit)).collect();
    {
        let mut a0 = init_assumps.clone();
        a0.push(bad_cur);
        match solver.solve(&a0) {
            SatOutcome::Sat(_) => return NativePdrOutcome::Fail { depth: 0 },
            SatOutcome::Unknown => return NativePdrOutcome::Unknown,
            SatOutcome::Unsat(_) => {}
        }
    }
    // 1-step init check (cycle 1): all latches = 0 AND T AND bad_next.
    {
        let mut a1 = init_assumps.clone();
        a1.push(bad_next);
        match solver.solve(&a1) {
            SatOutcome::Sat(_) => return NativePdrOutcome::Fail { depth: 1 },
            SatOutcome::Unknown => return NativePdrOutcome::Unknown,
            SatOutcome::Unsat(_) => {}
        }
    }

    // Frame activation variables: `act[f]` enables clauses of frame `f` at offset 0.
    // To stay monotone (`F_0 => F_1 => ... => F_k`), clause added to frame `f` is guarded by
    // activation literals of frames `<= f` (actually, in standard PDR, frame `f` owns clauses
    // whose highest valid frame is `f`, and checking `F_i` activates all frames `>= i`!).
    let mut frame_clauses: Vec<Vec<Vec<SatLit>>> = vec![Vec::new(), Vec::new()];
    let mut frame_acts: Vec<SatLit> = vec![solver.new_var() as SatLit, solver.new_var() as SatLit];

    // Add init clauses (`-l_j`) to frame 0.
    for j in 0..num_l {
        let lit = -((j + 1) as SatLit);
        frame_clauses[0].push(vec![lit]);
        solver.add_clause(vec![-frame_acts[0], l2s(lit, 0)]);
    }

    // Add `!bad_cur` to frame 1 (safe states).
    solver.add_clause(vec![-frame_acts[1], -bad_cur]);

    let add_clause_to_frame = |solver: &mut CdclSolver,
                               frame_clauses: &mut Vec<Vec<Vec<SatLit>>>,
                               frame_acts: &[SatLit],
                               f: usize,
                               cl: Vec<SatLit>| {
        if frame_clauses[f].contains(&cl) {
            return;
        }
        let mut sat_cl = Vec::with_capacity(cl.len() + 1);
        sat_cl.push(-frame_acts[f]);
        for &l in &cl {
            sat_cl.push(l2s(l, 0));
        }
        solver.add_clause(sat_cl);
        frame_clauses[f].push(cl);
    };

    // Check if cube `c` (conjunction of latch lits) is blocked relative to frame `f`:
    // i.e. `F_f & !c & T & c'` is UNSAT.
    let mut k = 1usize;
    while k < cfg.max_frames {
        // 1. Block all CTIs reaching `bad_next` from `F_k`.
        loop {
            let mut assumps: Vec<SatLit> = frame_acts[k..].to_vec();
            assumps.push(bad_next);
            match solver.solve(&assumps) {
                SatOutcome::Unsat(_) => break, // No more CTIs at frame k!
                SatOutcome::Unknown => return NativePdrOutcome::Unknown,
                SatOutcome::Sat(model) => {
                    // Extract predecessor state cube over latches from `model`.
                    let cube: Vec<SatLit> = (0..num_l)
                        .map(|j| {
                            if model[first_l + j] {
                                (j + 1) as SatLit
                            } else {
                                -((j + 1) as SatLit)
                            }
                        })
                        .collect();

                    // Priority queue of proof obligations `(frame, cube)` (min-heap by frame via Reverse).
                    let mut pq: BinaryHeap<std::cmp::Reverse<(usize, Vec<SatLit>)>> =
                        BinaryHeap::new();
                    pq.push(std::cmp::Reverse((k, cube)));

                    while let Some(std::cmp::Reverse((lvl, cur_cube))) = pq.pop() {
                        if lvl == 0 {
                            return NativePdrOutcome::Fail { depth: k + 1 };
                        }
                        // Check if `cur_cube` is already blocked at `lvl`.
                        let mut chk: Vec<SatLit> = frame_acts[lvl..].to_vec();
                        for &l in &cur_cube {
                            chk.push(l2s(l, 0));
                        }
                        match solver.solve(&chk) {
                            SatOutcome::Unsat(_) => continue,
                            SatOutcome::Unknown => return NativePdrOutcome::Unknown,
                            SatOutcome::Sat(_) => {}
                        }

                        // Query `F_{lvl-1} & T & cur_cube'` (with `!cur_cube` as extra clause? Standard IC3
                        // checks `F_{lvl-1} & !cur_cube & T & cur_cube'`, using a temporary guard literal).
                        let mut rel_assumps: Vec<SatLit> = frame_acts[(lvl - 1)..].to_vec();
                        let guard = solver.new_var() as SatLit;
                        let mut neg_cur: Vec<SatLit> =
                            cur_cube.iter().map(|&l| -l2s(l, 0)).collect();
                        neg_cur.push(-guard);
                        solver.add_clause(neg_cur);
                        rel_assumps.push(guard);
                        for &l in &cur_cube {
                            rel_assumps.push(l2s(l, stride));
                        }

                        match solver.solve(&rel_assumps) {
                            SatOutcome::Unknown => return NativePdrOutcome::Unknown,
                            SatOutcome::Sat(pred_model) => {
                                let pred_cube: Vec<SatLit> = (0..num_l)
                                    .map(|j| {
                                        if pred_model[first_l + j] {
                                            (j + 1) as SatLit
                                        } else {
                                            -((j + 1) as SatLit)
                                        }
                                    })
                                    .collect();
                                pq.push(std::cmp::Reverse((lvl - 1, pred_cube)));
                                pq.push(std::cmp::Reverse((lvl, cur_cube)));
                            }
                            SatOutcome::Unsat(core) => {
                                // Generalize `cur_cube` using failed-assumption core on next-state literals.
                                let core_set: HashSet<SatLit> = core.into_iter().collect();
                                let mut gen_cube: Vec<SatLit> = cur_cube
                                    .iter()
                                    .copied()
                                    .filter(|&l| core_set.contains(&l2s(l, stride)))
                                    .collect();
                                // Ensure `gen_cube` does not intersect initial state (all latches = 0).
                                // A cube intersects I iff it contains NO positive latch literal.
                                if !gen_cube.iter().any(|&l| l > 0) {
                                    if let Some(&pos) = cur_cube.iter().find(|&&l| l > 0) {
                                        gen_cube.push(pos);
                                    } else {
                                        // Reached initial state at `lvl`; true CEX length from I to Bad is (k - lvl) + 1.
                                        return NativePdrOutcome::Fail {
                                            depth: k.saturating_sub(lvl) + 1,
                                        };
                                    }
                                }
                                let mut cl: Vec<SatLit> =
                                    gen_cube.into_iter().map(|l| -l).collect();
                                cl.sort_unstable();
                                add_clause_to_frame(&mut solver, &mut frame_clauses, &frame_acts, lvl, cl);
                            }
                        }
                    }
                }
            }
        }

        // 2. Open new frame `k + 1` and propagate clauses forward.
        k += 1;
        frame_clauses.push(Vec::new());
        let new_act = solver.new_var() as SatLit;
        frame_acts.push(new_act);
        solver.add_clause(vec![-new_act, -bad_cur]);

        for i in 1..k {
            let mut to_move = Vec::new();
            for (ci, cl) in frame_clauses[i].iter().enumerate() {
                // Check if `F_i & T & !cl'` is UNSAT.
                let mut prop_assumps: Vec<SatLit> = frame_acts[i..].to_vec();
                for &l in cl {
                    prop_assumps.push(-l2s(l, stride));
                }
                match solver.solve(&prop_assumps) {
                    SatOutcome::Unsat(_) => to_move.push(ci),
                    SatOutcome::Sat(_) => {}
                    SatOutcome::Unknown => return NativePdrOutcome::Unknown,
                }
            }
            // Move propagated clauses from frame `i` to `i + 1`.
            for &ci in to_move.iter().rev() {
                let cl = frame_clauses[i].remove(ci);
                add_clause_to_frame(&mut solver, &mut frame_clauses, &frame_acts, i + 1, cl);
            }
            // Convergence check: if frame `i` is now empty, `F_{i+1}..=F_k` is an inductive invariant!
            if frame_clauses[i].is_empty() {
                let mut inv = Vec::new();
                for f in (i + 1)..=k {
                    inv.extend(frame_clauses[f].iter().cloned());
                }
                return NativePdrOutcome::Proved {
                    k,
                    invariant_clauses: inv,
                };
            }
        }
    }

    NativePdrOutcome::Unknown
}

/// Run Native Pure-Rust IC3/PDR on a `vf_ir::Module`.
pub fn run_native_pdr(m: &Module, cfg: &NativePdrConfig) -> Result<(ProveOutcome, Option<Vec<Vec<SatLit>>>)> {
    let aig_circ = aiger::bitblast_to_aig(m)?;
    let canonical = aig_circ.to_canonical_aig();
    match run_native_pdr_aig(&canonical, cfg) {
        NativePdrOutcome::Proved {
            k,
            invariant_clauses,
        } => Ok((ProveOutcome::Proved { k }, Some(invariant_clauses))),
        NativePdrOutcome::Fail { depth } => {
            // Reconstruct exact failing property name and word-level trace via BMC up to `depth + 1`.
            if let Ok(crate::bmc::BmcOutcome::Fail {
                property,
                step,
                trace,
            }) = crate::bmc::run_bmc(
                m,
                &crate::bmc::BmcConfig {
                    depth: depth + 1,
                    ..Default::default()
                },
            ) {
                return Ok((
                    ProveOutcome::Fail {
                        property,
                        step,
                        trace,
                    },
                    None,
                ));
            }
            Ok((
                ProveOutcome::Fail {
                    property: canonical
                        .output_names
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "assertion".into()),
                    step: depth,
                    trace: Vec::new(),
                },
                None,
            ))
        }
        NativePdrOutcome::Unknown => Ok((
            ProveOutcome::Unknown {
                max_k: cfg.max_frames,
            },
            None,
        )),
    }
}

/// Independently verify all inductive invariant proof obligations on a `CanonicalAig`
/// for `Inv(s) := ¬Bad(s) ∧ ∧_{c ∈ invariant_clauses} c(s)`:
/// 1. Initiation: `I => ¬Bad ∧ Inv_c` (`I & Bad` UNSAT and every clause satisfied at `latches = 0`)
/// 2. Consecution (Safety): `Inv & T => ¬Bad'` (`Inv & T & Bad'` is UNSAT)
/// 3. Consecution (Clauses): `Inv & T => Inv_c'` (for every `c`, `Inv & T & !c'` is UNSAT)
pub fn verify_aiger_inductive_invariant(
    aig: &CanonicalAig,
    invariant_clauses: &[Vec<SatLit>],
) -> Result<bool> {
    let num_l = aig.latches.len();
    let first_l = aig.first_latch_var() as usize;
    let stride = aig.max_var() as usize + 2;
    let const_false = stride;

    let l2s = |lit: SatLit, offset: usize| -> SatLit {
        let j = lit.unsigned_abs() as usize - 1;
        let v = (offset + first_l + j) as SatLit;
        if lit > 0 { v } else { -v }
    };

    // 1a. Initiation of clauses: every clause in `Inv_c` must hold at `all latches = 0`
    // (i.e., every clause contains at least one negative latch literal).
    for cl in invariant_clauses {
        if !cl.iter().any(|&l| l < 0) {
            return Ok(false);
        }
    }

    // Build solver with transition relation T (offset 0 -> offset `stride`).
    let mut solver = CdclSolver::new(stride * 2 + 2);
    solver.add_clause(vec![-(const_false as SatLit)]);
    encode_aig_gates(&mut solver, aig, 0, const_false);
    encode_aig_gates(&mut solver, aig, stride, const_false);
    for (j, &next_lit) in aig.latches.iter().enumerate() {
        let l_next = (stride + first_l + j) as SatLit;
        let rhs = aig_to_sat(next_lit, 0, const_false);
        solver.add_clause(vec![-l_next, rhs]);
        solver.add_clause(vec![l_next, -rhs]);
    }
    let bad_cur = encode_bad_lit(&mut solver, aig, 0, const_false);
    let bad_next = encode_bad_lit(&mut solver, aig, stride, const_false);

    // 1b. Initiation of safety: `I & Bad(0)` must be UNSAT.
    let mut init_bad: Vec<SatLit> = (0..num_l).map(|j| -((first_l + j) as SatLit)).collect();
    init_bad.push(bad_cur);
    if !matches!(solver.solve(&init_bad), SatOutcome::Unsat(_)) {
        return Ok(false);
    }

    // Assert `Inv(0) := ¬Bad(0) ∧ Inv_c(0)` permanently for consecution checks.
    solver.add_clause(vec![-bad_cur]);
    for cl in invariant_clauses {
        solver.add_clause(cl.iter().map(|&l| l2s(l, 0)).collect());
    }

    // 2. Consecution of safety: `Inv(0) & T & Bad(1)` must be UNSAT.
    if !matches!(solver.solve(&[bad_next]), SatOutcome::Unsat(_)) {
        return Ok(false);
    }

    // 3. Consecution of clauses: for every `cl` in `Inv_c`, `Inv(0) & T & !cl(1)` must be UNSAT.
    for cl in invariant_clauses {
        let neg_next: Vec<SatLit> = cl.iter().map(|&l| -l2s(l, stride)).collect();
        if !matches!(solver.solve(&neg_next), SatOutcome::Unsat(_)) {
            return Ok(false);
        }
    }

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vf_ir::{ConstBits, ExprKind, Ff, Property, PropertyKind, SignalKind};

    #[test]
    fn native_pdr_proves_bounded_counter_and_verifies_invariant() {
        let mut m = Module::new("tiny_cnt");
        let clk = m.add_signal("clk", 1, false, SignalKind::Input);
        m.signal_mut(clk).is_clock = true;
        let cnt = m.add_signal("cnt", 3, false, SignalKind::Reg);
        let e_cnt = m.sig_expr(cnt);
        let c0 = m.c_u64(3, 0);
        let c1 = m.c_u64(3, 1);
        let c3 = m.c_u64(3, 3);
        let lt3 = m.intern(1, ExprKind::Ult(e_cnt, c3));
        let inc = m.intern(3, ExprKind::Add(e_cnt, c1));
        let next = m.mux(lt3, inc, c0);
        m.ffs.push(Ff {
            signal: cnt,
            next,
            init: Some(ConstBits::zero(3)),
            clock: None,
            async_reset: None,
        });
        let le3 = m.intern(1, ExprKind::Ule(e_cnt, c3));
        let one = m.c_bool(true);
        m.properties.push(Property {
            name: "cnt_le_3".into(),
            kind: PropertyKind::Assert,
            cond: le3,
            en: one,
            source: None,
        });

        let aig = aiger::bitblast_to_aig(&m).unwrap().to_canonical_aig();
        let res = run_native_pdr_aig(&aig, &NativePdrConfig::default());
        match res {
            NativePdrOutcome::Proved {
                invariant_clauses, ..
            } => {
                assert!(
                    verify_aiger_inductive_invariant(&aig, &invariant_clauses).unwrap(),
                    "extracted invariant must pass independent 3-obligation check"
                );
            }
            other => panic!("expected NativePdrOutcome::Proved, got {other:?}"),
        }
    }

    #[test]
    fn cdcl_budget_exhaustion_returns_unknown_not_unsat() {
        // 3-var XOR-like CNF where first conflict occurs at decision level >= 1 (> assumptions.len() = 0),
        // so max_conflicts = 0 triggers budget exhaustion -> SatOutcome::Unknown (never Unsat).
        let mut solver = CdclSolver::new(3);
        solver.add_clause(vec![1, 2, 3]);
        solver.add_clause(vec![1, 2, -3]);
        solver.add_clause(vec![1, -2, 3]);
        solver.add_clause(vec![1, -2, -3]);
        solver.add_clause(vec![-1, 2, 3]);
        solver.add_clause(vec![-1, 2, -3]);
        solver.add_clause(vec![-1, -2, 3]);
        solver.add_clause(vec![-1, -2, -3]);
        let outcome = solver.solve_with_budget(&[], 0);
        assert!(
            matches!(outcome, SatOutcome::Unknown),
            "budget exhaustion must return SatOutcome::Unknown, got {outcome:?}"
        );
    }
}
