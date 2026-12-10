use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use vf_ir::{ConstBits, ExprId, ExprKind, Module, PropertyKind, SignalKind};

use crate::bmc::{run_bmc, BmcConfig, BmcOutcome};
use crate::cache::module_fingerprint;
use crate::equiv::build_miter_filtered;
use crate::kind::{run_kinduction, ProveConfig, ProveOutcome};
use crate::portfolio::{run_portfolio, PortfolioConfig};

#[derive(Debug, Clone)]
pub struct AssumptionCoreItem {
    pub name: String,
    /// `true` if removing this assumption causes the proof to fail or become unknown;
    /// `false` if the proof still holds without it (redundant / potential over-constraint).
    pub essential: bool,
}

#[derive(Debug, Clone)]
pub struct ProofCoreReport {
    pub total_signals: usize,
    pub coi_signals: usize,
    pub coi_signal_names: Vec<String>,
    pub uncovered_signal_names: Vec<String>,
    pub assumptions: Vec<AssumptionCoreItem>,
}

/// JasperGold Proof Core / Questa Formal Coverage equivalent:
/// 1. Computes exact Cone-of-Influence (COI) signal coverage for the proved assertions.
/// 2. Computes the minimal assumption core by testing each `Assume` individually to flag
///    redundant/unnecessary assumptions (over-constraint detection).
pub fn compute_proof_core(m: &Module, cfg: &PortfolioConfig) -> Result<ProofCoreReport> {
    let mut coi = m.clone();
    vf_ir::passes::coi_prune(&mut coi);

    let coi_driven: HashSet<_> = coi
        .comb
        .iter()
        .map(|c| c.signal)
        .chain(coi.ffs.iter().map(|f| f.signal))
        .collect();

    let mut coi_names = Vec::new();
    let mut uncov_names = Vec::new();
    for s in &m.signals {
        if s.name.starts_with('$') || s.kind == SignalKind::Input || s.is_clock {
            continue;
        }
        if coi_driven.contains(&s.id) {
            coi_names.push(s.name.clone());
        } else {
            uncov_names.push(s.name.clone());
        }
    }

    // Minimal assumption core: for each Assume property, drop it and test whether proof still holds.
    let assume_indices: Vec<usize> = m
        .properties
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PropertyKind::Assume)
        .map(|(i, _)| i)
        .collect();

    let mut assumptions = Vec::with_capacity(assume_indices.len());
    for idx in assume_indices {
        let name = m.properties[idx].name.clone();
        let mut without = m.clone();
        without.properties.remove(idx);
        let res = run_portfolio(&without, cfg)?;
        let essential = !matches!(res.outcome, ProveOutcome::Proved { .. });
        assumptions.push(AssumptionCoreItem { name, essential });
    }

    Ok(ProofCoreReport {
        total_signals: coi_names.len() + uncov_names.len(),
        coi_signals: coi_names.len(),
        coi_signal_names: coi_names,
        uncovered_signal_names: uncov_names,
        assumptions,
    })
}

/// All supported mutation operator categories.
pub const ALL_MUTATION_CATEGORIES: &[&str] = &[
    "cmp", "arith", "bitwise", "mux", "const", "ff", "comb",
];

#[derive(Debug, Clone)]
pub struct MutationConfig {
    pub depth: usize,
    pub max_mutants: usize,
    pub solver: String,
    /// Run formal equivalence checking on surviving mutants to classify equivalent/unobservable
    /// mutants (`EQ`) and exclude them from the denominator of the mutation kill score.
    pub check_equivalence: bool,
    /// Optional subset of mutation categories to enable (empty = all):
    /// `"cmp"`, `"arith"`, `"bitwise"`, `"mux"`, `"const"`, `"ff"`, `"comb"`.
    pub categories: Vec<String>,
    /// Optional path to a persistent JSON mutant database for incremental caching & resume.
    pub db_path: Option<PathBuf>,
    /// When `true`, ignore any existing cached entries in `db_path` and re-evaluate all mutants.
    pub reset_db: bool,
    /// Optional shell command for hybrid simulation/testbench evaluation.
    /// Invoked with `VF_MUTANT_SV`, `VF_MUTANT_IR`, `VF_MUTANT_ID`, `VF_MUTANT_FINGERPRINT`,
    /// `VF_MUTANT_DESC`, `VF_MUTANT_TARGET`. Non-zero exit code => killed by simulation (`COVERED_SIM`).
    pub sim_cmd: Option<String>,
}

impl Default for MutationConfig {
    fn default() -> Self {
        Self {
            depth: 12,
            max_mutants: 32,
            solver: "z3".to_string(),
            check_equivalence: true,
            categories: Vec::new(),
            db_path: None,
            reset_db: false,
            sim_cmd: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MutantStatus {
    /// Caught by at least one formal assertion (`COVERED_FORMAL`) or simulation testbench (`COVERED_SIM`).
    Killed,
    /// Survived all formal & simulation checks and not proved equivalent (`UNCOVERED` — spec gap!).
    Survived,
    /// Provably equivalent to golden RTL on all observable outputs under assumptions (`EQ`).
    Equivalent,
    /// Structurally identical / no-op mutation (`NOCHANGE`).
    NoChange,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutantResult {
    pub id: usize,
    pub fingerprint: String,
    pub category: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub description: String,
    pub status: MutantStatus,
    /// MCY-style triage tag: `"COVERED_FORMAL"`, `"COVERED_SIM"`, `"UNCOVERED"`, `"EQ"`, `"NOCHANGE"`.
    pub tag: String,
    /// `"formal"`, `"sim"`, or `None`.
    pub killed_by: Option<String>,
    pub detail: String,
    pub cached: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutationReport {
    pub total: usize,
    /// Non-equivalent, non-nochange mutants (`killed + survived`) used as the MCY score denominator.
    pub effective_total: usize,
    pub killed: usize,
    pub killed_formal: usize,
    pub killed_sim: usize,
    pub survived: usize,
    pub equivalent: usize,
    pub nochange: usize,
    pub cached_hits: usize,
    pub score_percent: f64,
    pub tag_counts: BTreeMap<String, usize>,
    pub mutants: Vec<MutantResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedMutantEntry {
    pub fingerprint: String,
    pub category: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub description: String,
    pub status: MutantStatus,
    pub tag: String,
    pub killed_by: Option<String>,
    pub detail: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct MutationDbFile {
    version: u32,
    entries: BTreeMap<String, CachedMutantEntry>,
}

/// Persistent JSON mutant database (MCY-style caching & incremental resume).
pub struct MutationDb {
    path: PathBuf,
    data: MutationDbFile,
}

impl MutationDb {
    pub fn open(path: &Path, reset: bool) -> Self {
        let data = if reset {
            MutationDbFile {
                version: 1,
                entries: BTreeMap::new(),
            }
        } else {
            fs::read_to_string(path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(MutationDbFile {
                    version: 1,
                    entries: BTreeMap::new(),
                })
        };
        Self {
            path: path.to_path_buf(),
            data,
        }
    }

    pub fn get(&self, fingerprint: &str) -> Option<&CachedMutantEntry> {
        self.data.entries.get(fingerprint)
    }

    pub fn insert(&mut self, entry: CachedMutantEntry) {
        self.data.entries.insert(entry.fingerprint.clone(), entry);
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(&self.data)?)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

struct MutantCandidate {
    category: &'static str,
    target: String,
    description: String,
    module: Module,
    nochange: bool,
}

fn collect_expr_children(kind: &ExprKind, out: &mut Vec<ExprId>) {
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
        | ExprKind::MemRead { addr: a, .. } => out.push(*a),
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
            out.push(*a);
            out.push(*b);
        }
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => {
            out.push(*cond);
            out.push(*then_val);
            out.push(*else_val);
        }
        ExprKind::Concat(parts) => out.extend(parts.iter().copied()),
    }
}

/// Walk RTL drivers (`ffs`, `comb`, `mem_writes`) to find which expression IDs belong to RTL logic
/// (excluding specification-only property expressions) and map each `ExprId` to its owning target(s).
fn map_rtl_expr_owners(m: &Module) -> HashMap<usize, Vec<String>> {
    let mut owners: HashMap<usize, Vec<String>> = HashMap::new();
    let mut walk_root = |root: ExprId, label: String| {
        let mut stack = vec![root];
        let mut visited = HashSet::new();
        let mut children = Vec::new();
        while let Some(eid) = stack.pop() {
            if !visited.insert(eid.0) {
                continue;
            }
            let entry = owners.entry(eid.0).or_default();
            if !entry.contains(&label) {
                entry.push(label.clone());
            }
            children.clear();
            collect_expr_children(&m.exprs[eid.0].kind, &mut children);
            stack.extend(children.iter().copied());
        }
    };

    for ff in &m.ffs {
        let sname = &m.signal(ff.signal).name;
        if sname.starts_with('$') {
            continue;
        }
        walk_root(ff.next, format!("ff `{sname}`"));
        if let Some(arst) = &ff.async_reset {
            walk_root(arst.cond, format!("ff `{sname}`"));
            walk_root(arst.reset_val, format!("ff `{sname}`"));
        }
    }
    for ca in &m.comb {
        let sname = &m.signal(ca.signal).name;
        if sname.starts_with('$') {
            continue;
        }
        walk_root(ca.value, format!("comb `{sname}`"));
    }
    for mw in &m.mem_writes {
        let mname = &m.memory(mw.mem).name;
        walk_root(mw.addr, format!("mem `{mname}`"));
        walk_root(mw.data, format!("mem `{mname}`"));
        walk_root(mw.enable, format!("mem `{mname}`"));
    }
    // Include internal FF/comb drivers only for exprs not already claimed by a user-visible signal.
    for ff in &m.ffs {
        let sname = &m.signal(ff.signal).name;
        if sname.starts_with('$') {
            walk_root(ff.next, format!("ff `{sname}`"));
        }
    }
    for ca in &m.comb {
        let sname = &m.signal(ca.signal).name;
        if sname.starts_with('$') {
            walk_root(ca.value, format!("comb `{sname}`"));
        }
    }

    owners
}

fn format_owner_target(owners: &[String]) -> String {
    let user_visible: Vec<&String> = owners.iter().filter(|s| !s.contains("`$")).collect();
    let list: Vec<&String> = if !user_visible.is_empty() {
        user_visible
    } else {
        owners.iter().collect()
    };
    match list.len() {
        0 => "rtl".to_string(),
        1 => list[0].clone(),
        2 => format!("{}, {}", list[0], list[1]),
        n => format!("{}, {} (+{})", list[0], list[1], n - 2),
    }
}

fn short_expr(m: &Module, id: ExprId) -> String {
    let s = vf_ir::fmt::fmt_expr(m, id);
    if s.len() > 48 {
        format!("{}...", &s[..45])
    } else {
        s
    }
}

fn category_enabled(cfg: &MutationConfig, cat: &str) -> bool {
    if cfg.categories.is_empty() {
        return true;
    }
    cfg.categories
        .iter()
        .any(|c| c.eq_ignore_ascii_case(cat) || c.eq_ignore_ascii_case("all"))
}

/// Clone every expression reachable from `m.properties` into fresh disjoint `ExprId`s so
/// mutating any RTL expression in-place (`mutated.exprs[idx].kind = ...`) can NEVER corrupt
/// an `Assert` or `Assume` that previously hash-consed onto the same `ExprId`.
fn detach_property_exprs(m: &mut Module) {
    let mut memo: HashMap<ExprId, ExprId> = HashMap::new();
    fn clone_expr(m: &mut Module, id: ExprId, memo: &mut HashMap<ExprId, ExprId>) -> ExprId {
        if let Some(&mapped) = memo.get(&id) {
            return mapped;
        }
        let node = m.exprs[id.0].clone();
        let new_kind = match node.kind {
            ExprKind::Const(c) => ExprKind::Const(c),
            ExprKind::Signal(s) => ExprKind::Signal(s),
            ExprKind::Not(a) => ExprKind::Not(clone_expr(m, a, memo)),
            ExprKind::Neg(a) => ExprKind::Neg(clone_expr(m, a, memo)),
            ExprKind::RedAnd(a) => ExprKind::RedAnd(clone_expr(m, a, memo)),
            ExprKind::RedOr(a) => ExprKind::RedOr(clone_expr(m, a, memo)),
            ExprKind::RedXor(a) => ExprKind::RedXor(clone_expr(m, a, memo)),
            ExprKind::Add(a, b) => ExprKind::Add(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Sub(a, b) => ExprKind::Sub(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Mul(a, b) => ExprKind::Mul(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::UDiv(a, b) => ExprKind::UDiv(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::SDiv(a, b) => ExprKind::SDiv(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::UMod(a, b) => ExprKind::UMod(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::SMod(a, b) => ExprKind::SMod(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::And(a, b) => ExprKind::And(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Or(a, b) => ExprKind::Or(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Xor(a, b) => ExprKind::Xor(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Shl(a, b) => ExprKind::Shl(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Lshr(a, b) => ExprKind::Lshr(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Ashr(a, b) => ExprKind::Ashr(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Eq(a, b) => ExprKind::Eq(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Ne(a, b) => ExprKind::Ne(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Ult(a, b) => ExprKind::Ult(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Ule(a, b) => ExprKind::Ule(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Slt(a, b) => ExprKind::Slt(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Sle(a, b) => ExprKind::Sle(clone_expr(m, a, memo), clone_expr(m, b, memo)),
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => ExprKind::Mux {
                cond: clone_expr(m, cond, memo),
                then_val: clone_expr(m, then_val, memo),
                else_val: clone_expr(m, else_val, memo),
            },
            ExprKind::Concat(parts) => {
                ExprKind::Concat(parts.into_iter().map(|p| clone_expr(m, p, memo)).collect())
            }
            ExprKind::Slice { expr, hi, lo } => ExprKind::Slice {
                expr: clone_expr(m, expr, memo),
                hi,
                lo,
            },
            ExprKind::Zext { expr, width } => ExprKind::Zext {
                expr: clone_expr(m, expr, memo),
                width,
            },
            ExprKind::Sext { expr, width } => ExprKind::Sext {
                expr: clone_expr(m, expr, memo),
                width,
            },
            ExprKind::MemRead { mem, addr } => ExprKind::MemRead {
                mem,
                addr: clone_expr(m, addr, memo),
            },
        };
        let new_id = ExprId(m.exprs.len());
        m.exprs.push(vf_ir::ExprNode {
            width: node.width,
            kind: new_kind,
        });
        memo.insert(id, new_id);
        new_id
    }

    let prop_roots: Vec<(ExprId, ExprId)> =
        m.properties.iter().map(|p| (p.cond, p.en)).collect();
    for (pi, (cond, en)) in prop_roots.into_iter().enumerate() {
        m.properties[pi].cond = clone_expr(m, cond, &mut memo);
        m.properties[pi].en = clone_expr(m, en, &mut memo);
    }
}

fn generate_candidates(coi: &Module, cfg: &MutationConfig) -> Vec<MutantCandidate> {
    let mut isolated = coi.clone();
    detach_property_exprs(&mut isolated);
    let coi = &isolated;
    let owners = map_rtl_expr_owners(coi);
    let mut buckets: BTreeMap<&'static str, Vec<MutantCandidate>> = BTreeMap::new();

    // 1. RTL expression operator & constant mutations.
    let mut expr_ids: Vec<usize> = owners.keys().copied().collect();
    expr_ids.sort_unstable();

    for idx in expr_ids {
        let target = format_owner_target(&owners[&idx]);
        let snippet = short_expr(coi, ExprId(idx));
        let kind = coi.exprs[idx].kind.clone();
        let width = coi.exprs[idx].width;

        match kind {
            // --- Comparison (`cmp`) ---
            ExprKind::Ult(a, b) if category_enabled(cfg, "cmp") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Ule(a, b);
                buckets.entry("cmp").or_default().push(MutantCandidate {
                    category: "cmp",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip `<` to `<=`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Ule(a, b) if category_enabled(cfg, "cmp") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Ult(a, b);
                buckets.entry("cmp").or_default().push(MutantCandidate {
                    category: "cmp",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip `<=` to `<`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Slt(a, b) if category_enabled(cfg, "cmp") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Sle(a, b);
                buckets.entry("cmp").or_default().push(MutantCandidate {
                    category: "cmp",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip signed `<` to `<=`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Sle(a, b) if category_enabled(cfg, "cmp") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Slt(a, b);
                buckets.entry("cmp").or_default().push(MutantCandidate {
                    category: "cmp",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip signed `<=` to `<`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Eq(a, b) if category_enabled(cfg, "cmp") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Ne(a, b);
                buckets.entry("cmp").or_default().push(MutantCandidate {
                    category: "cmp",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip `==` to `!=`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Ne(a, b) if category_enabled(cfg, "cmp") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Eq(a, b);
                buckets.entry("cmp").or_default().push(MutantCandidate {
                    category: "cmp",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip `!=` to `==`"),
                    module: mutated,
                    nochange: false,
                });
            }

            // --- Arithmetic & Shift (`arith`) ---
            ExprKind::Add(a, b) if category_enabled(cfg, "arith") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Sub(a, b);
                buckets.entry("arith").or_default().push(MutantCandidate {
                    category: "arith",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip `+` to `-`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Sub(a, b) if category_enabled(cfg, "arith") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Add(a, b);
                buckets.entry("arith").or_default().push(MutantCandidate {
                    category: "arith",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip `-` to `+`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Mul(a, b) if category_enabled(cfg, "arith") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Add(a, b);
                buckets.entry("arith").or_default().push(MutantCandidate {
                    category: "arith",
                    target,
                    description: format!("expr#{idx} in {snippet}: replace `*` with `+`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Shl(a, b) if category_enabled(cfg, "arith") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Lshr(a, b);
                buckets.entry("arith").or_default().push(MutantCandidate {
                    category: "arith",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip `<<` to `>>`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Lshr(a, b) if category_enabled(cfg, "arith") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Shl(a, b);
                buckets.entry("arith").or_default().push(MutantCandidate {
                    category: "arith",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip `>>` to `<<`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Ashr(a, b) if category_enabled(cfg, "arith") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Lshr(a, b);
                buckets.entry("arith").or_default().push(MutantCandidate {
                    category: "arith",
                    target,
                    description: format!("expr#{idx} in {snippet}: replace arithmetic `>>>` with logical `>>`"),
                    module: mutated,
                    nochange: false,
                });
            }

            // --- Bitwise & Logical (`bitwise`) ---
            ExprKind::And(a, b) if category_enabled(cfg, "bitwise") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Or(a, b);
                buckets.entry("bitwise").or_default().push(MutantCandidate {
                    category: "bitwise",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip `&` to `|`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Or(a, b) if category_enabled(cfg, "bitwise") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::And(a, b);
                buckets.entry("bitwise").or_default().push(MutantCandidate {
                    category: "bitwise",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip `|` to `&`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Xor(a, b) if category_enabled(cfg, "bitwise") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Or(a, b);
                buckets.entry("bitwise").or_default().push(MutantCandidate {
                    category: "bitwise",
                    target,
                    description: format!("expr#{idx} in {snippet}: replace `^` with `|`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::Not(a) if category_enabled(cfg, "bitwise") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = mutated.exprs[a.0].kind.clone();
                buckets.entry("bitwise").or_default().push(MutantCandidate {
                    category: "bitwise",
                    target,
                    description: format!("expr#{idx} in {snippet}: remove bitwise inversion `~`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::RedAnd(a) if category_enabled(cfg, "bitwise") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::RedOr(a);
                buckets.entry("bitwise").or_default().push(MutantCandidate {
                    category: "bitwise",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip reduction `&` to `|`"),
                    module: mutated,
                    nochange: false,
                });
            }
            ExprKind::RedOr(a) if category_enabled(cfg, "bitwise") => {
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::RedAnd(a);
                buckets.entry("bitwise").or_default().push(MutantCandidate {
                    category: "bitwise",
                    target,
                    description: format!("expr#{idx} in {snippet}: flip reduction `|` to `&`"),
                    module: mutated,
                    nochange: false,
                });
            }

            // --- Control-Flow / Mux (`mux`) ---
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } if category_enabled(cfg, "mux") => {
                let same_branch = then_val == else_val;
                // Invert branches
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Mux {
                    cond,
                    then_val: else_val,
                    else_val: then_val,
                };
                buckets.entry("mux").or_default().push(MutantCandidate {
                    category: "mux",
                    target: target.clone(),
                    description: format!("expr#{idx} in {snippet}: invert mux branches"),
                    module: mutated,
                    nochange: same_branch,
                });
                // Force-true branch (only if distinct)
                if !same_branch {
                    let mut m_true = coi.clone();
                    let one = m_true.c_bool(true);
                    m_true.exprs[idx].kind = ExprKind::Mux {
                        cond: one,
                        then_val,
                        else_val,
                    };
                    buckets.entry("mux").or_default().push(MutantCandidate {
                        category: "mux",
                        target,
                        description: format!("expr#{idx} in {snippet}: force mux condition true"),
                        module: m_true,
                        nochange: false,
                    });
                }
            }

            // --- Constant Perturbations (`const`) ---
            ExprKind::Const(c) if category_enabled(cfg, "const") && width >= 2 => {
                let mut bits: Vec<u8> = c.bits.bytes().collect();
                if let Some(last) = bits.last_mut() {
                    *last = if *last == b'0' { b'1' } else { b'0' };
                }
                let flipped = ConstBits::new(
                    c.width,
                    String::from_utf8(bits).unwrap_or_else(|_| c.bits.clone()),
                );
                let mut mutated = coi.clone();
                mutated.exprs[idx].kind = ExprKind::Const(flipped.clone());
                buckets.entry("const").or_default().push(MutantCandidate {
                    category: "const",
                    target,
                    description: format!(
                        "expr#{idx}: perturb const {}'b{} -> {}'b{}",
                        c.width, c.bits, flipped.width, flipped.bits
                    ),
                    module: mutated,
                    nochange: false,
                });
            }
            _ => {}
        }
    }

    // 2. Flip-flop next-state mutations (`ff`): stuck-at-0, stuck-at-1, hold/freeze.
    if category_enabled(cfg, "ff") {
        for fi in 0..coi.ffs.len() {
            let sig_id = coi.ffs[fi].signal;
            let sname = coi.signal(sig_id).name.clone();
            if sname.starts_with('$') {
                continue;
            }
            let w = coi.signal(sig_id).width;
            let target = format!("ff `{sname}`");

            // Stuck-at-0
            let mut m0 = coi.clone();
            let z = m0.c_u64(w, 0);
            let is_nochange0 = m0.ffs[fi].next == z;
            m0.ffs[fi].next = z;
            buckets.entry("ff").or_default().push(MutantCandidate {
                category: "ff",
                target: target.clone(),
                description: format!("ff `{sname}`: stuck-at-0 next-state"),
                module: m0,
                nochange: is_nochange0,
            });

            // Hold / freeze (register never updates)
            let mut m_hold = coi.clone();
            let cur = m_hold.sig_expr(sig_id);
            let is_nochange_hold = m_hold.ffs[fi].next == cur;
            m_hold.ffs[fi].next = cur;
            buckets.entry("ff").or_default().push(MutantCandidate {
                category: "ff",
                target: target.clone(),
                description: format!("ff `{sname}`: freeze/hold state (drop update)"),
                module: m_hold,
                nochange: is_nochange_hold,
            });

            // Stuck-at-1 (all ones)
            let mut m1 = coi.clone();
            let ones = m1.c_bits(ConstBits::new(w, "1".repeat(w as usize)));
            let is_nochange1 = m1.ffs[fi].next == ones;
            m1.ffs[fi].next = ones;
            buckets.entry("ff").or_default().push(MutantCandidate {
                category: "ff",
                target,
                description: format!("ff `{sname}`: stuck-at-1 next-state"),
                module: m1,
                nochange: is_nochange1,
            });
        }
    }

    // 3. Combinational driver mutations (`comb`): stuck-at-0, stuck-at-1 / invert.
    if category_enabled(cfg, "comb") {
        for ci in 0..coi.comb.len() {
            let sig_id = coi.comb[ci].signal;
            let sname = coi.signal(sig_id).name.clone();
            if sname.starts_with('$') {
                continue;
            }
            let w = coi.signal(sig_id).width;
            let target = format!("comb `{sname}`");

            // Stuck-at-0
            let mut m0 = coi.clone();
            let z = m0.c_u64(w, 0);
            let is_nochange0 = m0.comb[ci].value == z;
            m0.comb[ci].value = z;
            buckets.entry("comb").or_default().push(MutantCandidate {
                category: "comb",
                target: target.clone(),
                description: format!("comb `{sname}`: stuck-at-0 driver"),
                module: m0,
                nochange: is_nochange0,
            });

            // 1-bit invert or multi-bit stuck-at-1
            if w == 1 {
                let mut minv = coi.clone();
                let orig = minv.comb[ci].value;
                let inv = minv.not(orig);
                minv.comb[ci].value = inv;
                buckets.entry("comb").or_default().push(MutantCandidate {
                    category: "comb",
                    target,
                    description: format!("comb `{sname}`: invert 1-bit driver"),
                    module: minv,
                    nochange: false,
                });
            } else {
                let mut m1 = coi.clone();
                let ones = m1.c_bits(ConstBits::new(w, "1".repeat(w as usize)));
                let is_nochange1 = m1.comb[ci].value == ones;
                m1.comb[ci].value = ones;
                buckets.entry("comb").or_default().push(MutantCandidate {
                    category: "comb",
                    target,
                    description: format!("comb `{sname}`: stuck-at-1 driver"),
                    module: m1,
                    nochange: is_nochange1,
                });
            }
        }
    }

    // Stratified round-robin selection across categories up to `cfg.max_mutants` so
    // balanced operator classes are always sampled even when `max_mutants` is small.
    let order = ["cmp", "arith", "ff", "mux", "bitwise", "comb", "const"];
    let mut selected = Vec::with_capacity(cfg.max_mutants);
    let mut queues: HashMap<&str, std::collections::VecDeque<MutantCandidate>> = buckets
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect();
    while selected.len() < cfg.max_mutants {
        let mut progressed = false;
        for &cat in &order {
            if selected.len() >= cfg.max_mutants {
                break;
            }
            if let Some(q) = queues.get_mut(cat) {
                if let Some(item) = q.pop_front() {
                    selected.push(item);
                    progressed = true;
                }
            }
        }
        if !progressed {
            break;
        }
    }

    selected
}

enum EquivCheck {
    Equivalent { k: usize },
    NotEquivalent { step: usize },
    Inconclusive,
}

/// Check whether `mutated` is functionally equivalent to `golden` on all driven observable outputs
/// (or driven non-internal registers if no output port is in the COI) under the module's assumptions.
fn check_mutant_equivalent(
    golden: &Module,
    mutated: &Module,
    depth: usize,
    solver: &str,
) -> EquivCheck {
    let driven: HashSet<_> = golden
        .comb
        .iter()
        .map(|c| c.signal)
        .chain(golden.ffs.iter().map(|f| f.signal))
        .collect();

    let driven_outputs: Vec<String> = golden
        .signals
        .iter()
        .filter(|s| s.kind == SignalKind::Output && driven.contains(&s.id))
        .map(|s| s.name.clone())
        .collect();

    let miter = if !driven_outputs.is_empty() {
        match build_miter_filtered(golden, mutated, &driven_outputs, &[]) {
            Ok(m) => m,
            Err(_) => return EquivCheck::Inconclusive,
        }
    } else {
        // Fallback when no Output port is driven in the COI: compare all driven non-internal Regs.
        let mut g2 = golden.clone();
        let mut m2 = mutated.clone();
        let mut promoted = Vec::new();
        for s in &mut g2.signals {
            if s.kind == SignalKind::Reg && !s.name.starts_with('$') && driven.contains(&s.id) {
                s.kind = SignalKind::Output;
                promoted.push(s.name.clone());
            }
        }
        for s in &mut m2.signals {
            if promoted.iter().any(|n| n == &s.name) {
                s.kind = SignalKind::Output;
            }
        }
        if promoted.is_empty() {
            return EquivCheck::Inconclusive;
        }
        match build_miter_filtered(&g2, &m2, &promoted, &[]) {
            Ok(m) => m,
            Err(_) => return EquivCheck::Inconclusive,
        }
    };

    // Fast BMC first: if outputs diverge at any cycle, it's definitely NOT equivalent.
    if let Ok(BmcOutcome::Fail { step, .. }) = run_bmc(
        &miter,
        &BmcConfig {
            depth,
            solver: solver.to_string(),
            skip: 0,
            append: 0,
        },
    ) {
        return EquivCheck::NotEquivalent { step };
    }

    // Attempt unbounded equivalence proof via k-induction.
    match run_kinduction(
        &miter,
        &ProveConfig {
            max_k: depth.min(6),
            solver: solver.to_string(),
        },
    ) {
        Ok(ProveOutcome::Proved { k }) => EquivCheck::Equivalent { k },
        Ok(ProveOutcome::Fail { step, .. }) => EquivCheck::NotEquivalent { step },
        _ => EquivCheck::Inconclusive,
    }
}

fn resolve_posix_shell() -> Option<String> {
    if !cfg!(windows) {
        return Some("sh".to_string());
    }
    if vf_smt::solver::is_solver_available("sh") {
        return Some(vf_smt::solver::resolve_solver_bin("sh"));
    }
    for cand in [
        r"C:\Program Files\Git\bin\sh.exe",
        r"C:\Program Files\Git\usr\bin\sh.exe",
        r"C:\Program Files (x86)\Git\bin\sh.exe",
        r"C:\msys64\usr\bin\sh.exe",
    ] {
        if std::path::Path::new(cand).is_file() {
            return Some(cand.to_string());
        }
    }
    None
}

/// Run an external simulation / testbench command on a mutated RTL module.
/// Returns `Ok(Some(detail))` if the testbench killed the mutant (non-zero exit code),
/// `Ok(None)` if the mutant survived (exit code 0), or `Err(...)` if the shell failed to spawn.
fn run_sim_command(
    sim_cmd: &str,
    id: usize,
    fingerprint: &str,
    target: &str,
    desc: &str,
    mutated: &Module,
) -> Result<Option<String>> {
    let tmp_dir = std::env::temp_dir().join("vf_mutate_sim");
    let _ = fs::create_dir_all(&tmp_dir);
    let unique = format!("mut_{}_{}_{}", std::process::id(), id, &fingerprint[..8]);
    let sv_path = tmp_dir.join(format!("{unique}.sv"));
    let ir_path = tmp_dir.join(format!("{unique}.ir"));

    let _ = fs::write(&sv_path, vf_ir::fmt::emit_verilog(mutated));
    let _ = fs::write(&ir_path, vf_ir::fmt::dump_module(mutated));

    let mut cmd = if let Some(sh_bin) = resolve_posix_shell() {
        let mut c = Command::new(sh_bin);
        c.arg("-c").arg(sim_cmd);
        c
    } else if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(sim_cmd);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c").arg(sim_cmd);
        c
    };

    let output = cmd
        .env("VF_MUTANT_ID", id.to_string())
        .env("VF_MUTANT_FINGERPRINT", fingerprint)
        .env("VF_MUTANT_TARGET", target)
        .env("VF_MUTANT_DESC", desc)
        .env("VF_MUTANT_SV", &sv_path)
        .env("VF_MUTANT_IR", &ir_path)
        .output();

    let _ = fs::remove_file(&sv_path);
    let _ = fs::remove_file(&ir_path);

    match output {
        Ok(out) if !out.status.success() => {
            let code = out.status.code().unwrap_or(-1);
            let stderr_s = String::from_utf8_lossy(&out.stderr);
            let stdout_s = String::from_utf8_lossy(&out.stdout);
            let msg = stderr_s
                .lines()
                .next()
                .or_else(|| stdout_s.lines().next())
                .unwrap_or("")
                .trim()
                .to_string();
            if msg.is_empty() {
                Ok(Some(format!("killed by sim command (exit code {code})")))
            } else {
                Ok(Some(format!("killed by sim command (exit {code}): {msg}")))
            }
        }
        Ok(_) => Ok(None),
        Err(e) => Err(anyhow::anyhow!("failed to spawn sim command shell: {e}")),
    }
}

/// MCY-Class Formal Mutation Testing (`veloformal mutate`):
/// 1. Injects targeted RTL bugs across 7 operator categories (`cmp`, `arith`, `bitwise`, `mux`,
///    `const`, `ff`, `comb`) strictly inside the RTL Cone-of-Influence (never mutating spec logic).
/// 2. Evaluates mutants in parallel using formal BMC + k-induction and optional hybrid simulation
///    (`--sim-cmd`), with persistent JSON database caching & incremental resume (`--db`).
/// 3. Runs formal equivalence filtering (`EQ` check) on surviving mutants to eliminate
///    equivalent/unobservable false positives from the mutation score denominator.
pub fn run_mutation_analysis(base: &Module, cfg: &MutationConfig) -> Result<MutationReport> {
    let has_asserts = base
        .properties
        .iter()
        .any(|p| p.kind == PropertyKind::Assert);

    // If there are formal assertions, prune to their COI; otherwise (pure sim mode), use full module.
    let mut coi = base.clone();
    if has_asserts {
        vf_ir::passes::coi_prune(&mut coi);
    }

    let candidates = generate_candidates(&coi, cfg);
    let mut db = cfg
        .db_path
        .as_deref()
        .map(|p| MutationDb::open(p, cfg.reset_db));

    let tag_ctx = format!(
        "mut:d{}:eq{}:fa{}:sim{}",
        cfg.depth,
        cfg.check_equivalence,
        has_asserts,
        cfg.sim_cmd.as_deref().unwrap_or("")
    );

    let resolve_source = |target: &str, desc: &str| -> Option<String> {
        if let Some(rest) = desc.strip_prefix("expr#") {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(idx) = digits.parse::<usize>() {
                if let Some(loc) = coi.expr_source(ExprId(idx)) {
                    return Some(loc.to_string());
                }
            }
        }
        if let Some(start) = target.find('`') {
            if let Some(end) = target[start + 1..].find('`') {
                let sname = &target[start + 1..start + 1 + end];
                if let Some(&sid) = coi.signal_by_name.get(sname) {
                    if let Some(loc) = coi.signal_source(sid) {
                        return Some(loc.to_string());
                    }
                }
            }
        }
        None
    };

    let mut results: Vec<Option<MutantResult>> = vec![None; candidates.len()];
    let mut to_eval: Vec<(usize, String, Option<String>, MutantCandidate)> = Vec::new();
    let mut cached_hits = 0usize;

    for (id, cand) in candidates.into_iter().enumerate() {
        let fp = module_fingerprint(&cand.module, &tag_ctx);
        let source = resolve_source(&cand.target, &cand.description);
        if cand.nochange {
            results[id] = Some(MutantResult {
                id,
                fingerprint: fp,
                category: cand.category.to_string(),
                target: cand.target,
                source,
                description: cand.description,
                status: MutantStatus::NoChange,
                tag: "NOCHANGE".to_string(),
                killed_by: None,
                detail: "structurally identical to golden RTL".to_string(),
                cached: false,
            });
            continue;
        }
        if let Some(ref db_ref) = db {
            if let Some(hit) = db_ref.get(&fp) {
                cached_hits += 1;
                results[id] = Some(MutantResult {
                    id,
                    fingerprint: fp,
                    category: hit.category.clone(),
                    target: hit.target.clone(),
                    source: hit.source.clone().or(source),
                    description: hit.description.clone(),
                    status: hit.status,
                    tag: hit.tag.clone(),
                    killed_by: hit.killed_by.clone(),
                    detail: format!("{} [cached]", hit.detail),
                    cached: true,
                });
                continue;
            }
        }
        to_eval.push((id, fp, source, cand));
    }

    // Evaluate uncached mutants in parallel batches (up to 4 threads).
    let depth = cfg.depth;
    let solver = cfg.solver.clone();
    let check_eq = cfg.check_equivalence;
    let sim_cmd = cfg.sim_cmd.clone();

    for chunk in to_eval.chunks(4) {
        let handles: Vec<_> = chunk
            .iter()
            .map(|(id, fp, source, cand)| {
                let id = *id;
                let fp = fp.clone();
                let source = source.clone();
                let category = cand.category.to_string();
                let target = cand.target.clone();
                let desc = cand.description.clone();
                let mutated = cand.module.clone();
                let golden = coi.clone();
                let s = solver.clone();
                let sim = sim_cmd.clone();

                thread::spawn(move || {
                    // Stage 1: Formal assertion check (if assertions exist).
                    // Note: `run_bmc(depth)` already checks all steps `0..depth`, so running a
                    // redundant `run_kinduction(max_k = depth.min(4))` afterward can never find a
                    // shorter failure and only wastes 2 extra solver spawns per surviving mutant.
                    if has_asserts {
                        let bmc = run_bmc(
                            &mutated,
                            &BmcConfig {
                                depth,
                                solver: s.clone(),
                                skip: 0,
                                append: 0,
                            },
                        );
                        if let Ok(BmcOutcome::Fail { property, step, .. }) = bmc {
                            return MutantResult {
                                id,
                                fingerprint: fp,
                                category,
                                target,
                                source,
                                description: desc,
                                status: MutantStatus::Killed,
                                tag: "COVERED_FORMAL".to_string(),
                                killed_by: Some("formal".to_string()),
                                detail: format!("killed by `{property}` at cycle {step}"),
                                cached: false,
                            };
                        }
                    }

                    // Stage 2: Hybrid simulation / external testbench command (if configured).
                    if let Some(ref cmd) = sim {
                        if let Ok(Some(sim_detail)) =
                            run_sim_command(cmd, id, &fp, &target, &desc, &mutated)
                        {
                            return MutantResult {
                                id,
                                fingerprint: fp,
                                category,
                                target,
                                source,
                                description: desc,
                                status: MutantStatus::Killed,
                                tag: "COVERED_SIM".to_string(),
                                killed_by: Some("sim".to_string()),
                                detail: sim_detail,
                                cached: false,
                            };
                        }
                    }

                    // Stage 3: Equivalent-mutant formal filtering (`EQ` check).
                    let eq_note = if check_eq {
                        match check_mutant_equivalent(&golden, &mutated, depth, &s) {
                            EquivCheck::Equivalent { k } => {
                                return MutantResult {
                                    id,
                                    fingerprint: fp,
                                    category,
                                    target,
                                    source,
                                    description: desc,
                                    status: MutantStatus::Equivalent,
                                    tag: "EQ".to_string(),
                                    killed_by: None,
                                    detail: format!(
                                        "provably equivalent to golden RTL under assumptions (k={k})"
                                    ),
                                    cached: false,
                                };
                            }
                            EquivCheck::NotEquivalent { step } => {
                                format!("; non-equivalent (outputs diverge at cycle {step})")
                            }
                            EquivCheck::Inconclusive => String::new(),
                        }
                    } else {
                        String::new()
                    };

                    MutantResult {
                        id,
                        fingerprint: fp,
                        category,
                        target,
                        source,
                        description: desc,
                        status: MutantStatus::Survived,
                        tag: "UNCOVERED".to_string(),
                        killed_by: None,
                        detail: format!(
                            "survived depth {depth}{eq_note} (potential spec coverage gap)"
                        ),
                        cached: false,
                    }
                })
            })
            .collect();

        for h in handles {
            if let Ok(r) = h.join() {
                if let Some(ref mut db_mut) = db {
                    db_mut.insert(CachedMutantEntry {
                        fingerprint: r.fingerprint.clone(),
                        category: r.category.clone(),
                        target: r.target.clone(),
                        source: r.source.clone(),
                        description: r.description.clone(),
                        status: r.status,
                        tag: r.tag.clone(),
                        killed_by: r.killed_by.clone(),
                        detail: r.detail.clone(),
                    });
                }
                let rid = r.id;
                results[rid] = Some(r);
            }
        }
    }

    if let Some(ref db_ref) = db {
        db_ref.save()?;
    }

    let final_results: Vec<MutantResult> = results.into_iter().flatten().collect();
    let total = final_results.len();
    let mut killed = 0usize;
    let mut killed_formal = 0usize;
    let mut killed_sim = 0usize;
    let mut survived = 0usize;
    let mut equivalent = 0usize;
    let mut nochange = 0usize;
    let mut tag_counts: BTreeMap<String, usize> = BTreeMap::new();

    for r in &final_results {
        *tag_counts.entry(r.tag.clone()).or_insert(0) += 1;
        match r.status {
            MutantStatus::Killed => {
                killed += 1;
                if r.killed_by.as_deref() == Some("sim") {
                    killed_sim += 1;
                } else {
                    killed_formal += 1;
                }
            }
            MutantStatus::Survived => survived += 1,
            MutantStatus::Equivalent => equivalent += 1,
            MutantStatus::NoChange => nochange += 1,
        }
    }

    let effective_total = killed + survived;
    let score_percent = if effective_total == 0 {
        100.0
    } else {
        (killed as f64 / effective_total as f64) * 100.0
    };

    Ok(MutationReport {
        total,
        effective_total,
        killed,
        killed_formal,
        killed_sim,
        survived,
        equivalent,
        nochange,
        cached_hits,
        score_percent,
        tag_counts,
        mutants: final_results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vf_ir::{CombAssign, Ff, Property};

    /// Build a small counter module with a dead/assumption-masked branch so we can verify:
    /// - Real bugs are killed by assertions (`COVERED_FORMAL`)
    /// - Equivalent/masked mutations are classified as `EQ` and excluded from `effective_total`
    fn make_counter_with_masked_branch() -> Module {
        let mut m = Module::new("masked_counter");
        let clk = m.add_signal("clk", 1, false, SignalKind::Input);
        m.signal_mut(clk).is_clock = true;
        let rst = m.add_signal("rst", 1, false, SignalKind::Input);
        let dead_en = m.add_signal("dead_en", 1, false, SignalKind::Input);
        let count = m.add_signal("count", 4, false, SignalKind::Reg);
        let out = m.add_signal("out", 4, false, SignalKind::Output);

        let e_rst = m.sig_expr(rst);
        let e_dead = m.sig_expr(dead_en);
        let e_cnt = m.sig_expr(count);
        let c0 = m.c_u64(4, 0);
        let c1 = m.c_u64(4, 1);
        let c5 = m.c_u64(4, 5);
        let c7 = m.c_u64(4, 7);
        let one = m.c_bool(true);

        // dead_en is assumed always 0 => any mutation inside the `dead_en ? ...` branch is EQ!
        let not_dead = m.not(e_dead);
        m.properties.push(Property {
            name: "assume_no_dead".into(),
            kind: PropertyKind::Assume,
            cond: not_dead,
            en: one,
            source: None,
        });

        let lt5 = m.intern(1, ExprKind::Ult(e_cnt, c5));
        let inc = m.intern(4, ExprKind::Add(e_cnt, c1));
        let normal_next = m.mux(lt5, inc, c0);
        // Dead branch uses `count & 7` when dead_en==1 (unreachable under assumption).
        let dead_expr = m.intern(4, ExprKind::And(e_cnt, c7));
        let with_dead = m.mux(e_dead, dead_expr, normal_next);
        let next = m.mux(e_rst, c0, with_dead);

        m.ffs.push(Ff {
            signal: count,
            next,
            init: Some(ConstBits::zero(4)),
            clock: None,
            async_reset: None,
        });
        m.comb.push(CombAssign {
            signal: out,
            value: e_cnt,
        });

        // Assert count <= 5
        let le5 = m.intern(1, ExprKind::Ule(e_cnt, c5));
        m.properties.push(Property {
            name: "bounded_5".into(),
            kind: PropertyKind::Assert,
            cond: le5,
            en: one,
            source: None,
        });
        m
    }

    #[test]
    fn eq_filtering_classifies_masked_bitwise_mutant_as_equivalent() {
        let m = make_counter_with_masked_branch();
        let rep = run_mutation_analysis(
            &m,
            &MutationConfig {
                depth: 8,
                max_mutants: 16,
                solver: "z3".into(),
                check_equivalence: true,
                categories: vec!["bitwise".into()],
                ..Default::default()
            },
        )
        .expect("mutation analysis failed");

        assert!(
            rep.equivalent >= 1,
            "expected masked bitwise mutant to be classified EQ, got: {rep:#?}"
        );
        assert_eq!(rep.tag_counts.get("EQ").copied().unwrap_or(0), rep.equivalent);
        assert_eq!(rep.effective_total, rep.killed + rep.survived);
    }

    #[test]
    fn persistent_db_caches_and_resumes_mutants() {
        let m = make_counter_with_masked_branch();
        let db_path = std::env::temp_dir().join(format!(
            "vf_mut_db_test_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&db_path);

        let cfg1 = MutationConfig {
            depth: 6,
            max_mutants: 6,
            solver: "z3".into(),
            check_equivalence: true,
            categories: vec!["cmp".into(), "ff".into()],
            db_path: Some(db_path.clone()),
            reset_db: false,
            sim_cmd: None,
        };
        let r1 = run_mutation_analysis(&m, &cfg1).expect("first run failed");
        assert_eq!(r1.cached_hits, 0);
        assert!(r1.total > 0);
        assert!(db_path.exists());

        // Second run hits cache for every evaluated mutant.
        let r2 = run_mutation_analysis(&m, &cfg1).expect("second run failed");
        assert_eq!(r2.cached_hits, r1.total - r1.nochange);
        assert_eq!(r2.killed, r1.killed);
        assert_eq!(r2.equivalent, r1.equivalent);

        // Reset DB forces fresh evaluation.
        let mut cfg_reset = cfg1.clone();
        cfg_reset.reset_db = true;
        let r3 = run_mutation_analysis(&m, &cfg_reset).expect("reset run failed");
        assert_eq!(r3.cached_hits, 0);

        let _ = fs::remove_file(&db_path);
    }

    #[test]
    fn hybrid_sim_cmd_kills_mutants_and_emits_sv() {
        let mut m = make_counter_with_masked_branch();
        // Drop formal assertions so pure hybrid sim mode runs on all mutants!
        m.properties.clear();

        let rep = run_mutation_analysis(
            &m,
            &MutationConfig {
                depth: 4,
                max_mutants: 4,
                solver: "z3".into(),
                check_equivalence: false,
                categories: vec!["ff".into()],
                db_path: None,
                reset_db: false,
                // Verify VF_MUTANT_SV exists and contains `module masked_counter`, then exit 1 (killed).
                sim_cmd: Some(
                    "grep -q 'module masked_counter' \"$VF_MUTANT_SV\" && exit 1 || exit 0".into(),
                ),
            },
        )
        .expect("hybrid sim mutation failed");

        assert!(rep.total > 0);
        assert_eq!(rep.killed_sim, rep.effective_total);
        assert_eq!(rep.killed_formal, 0);
        assert_eq!(
            rep.tag_counts.get("COVERED_SIM").copied().unwrap_or(0),
            rep.killed_sim
        );
    }
}
