use anyhow::{anyhow, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use vf_engine::kind::{run_kinduction, ProveConfig, ProveOutcome};
use vf_engine::pdr::{run_pdr, PdrConfig};
use vf_ir::{
    ClockEdge, ClockSpec, ConstBits, ExprId, ExprKind, Ff, Module, Property, PropertyKind,
    SignalId, SignalKind,
};
use vf_smt::solver::TraceFrame;

#[derive(Debug, Clone, Default)]
pub struct SdcConstraints {
    /// Clock port name -> period (ns) from `create_clock`.
    pub clocks: HashMap<String, f64>,
    /// Asynchronous clock groups from `set_clock_groups -asynchronous`.
    pub async_groups: Vec<Vec<String>>,
    /// Waived clock-to-clock false paths `(src_clk, dst_clk)` from `set_false_path`.
    pub false_paths: Vec<(String, String)>,
}

impl SdcConstraints {
    pub fn is_false_path(&self, src_clk: &str, dst_clk: &str) -> bool {
        self.false_paths
            .iter()
            .any(|(a, b)| (a == src_clk && b == dst_clk) || (a == "*" && b == dst_clk) || (a == src_clk && b == "*"))
    }
}

pub fn parse_sdc_file(path: &Path) -> Result<SdcConstraints> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read SDC file {}", path.display()))?;
    Ok(parse_sdc_str(&text))
}

pub fn parse_sdc_str(text: &str) -> SdcConstraints {
    let mut sdc = SdcConstraints::default();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("create_clock") {
            let period = extract_flag_val(line, "-period")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(10.0);
            if let Some(port) = extract_bracket_arg(line, "get_ports")
                .or_else(|| extract_flag_val(line, "-name"))
            {
                for tok in port.split_whitespace() {
                    sdc.clocks.insert(tok.trim_matches(&['{', '}'][..]).to_string(), period);
                }
            }
        } else if line.starts_with("set_clock_groups") && line.contains("-async") {
            let mut rest = line;
            while let Some(pos) = rest.find("-group") {
                rest = rest[pos + 6..].trim_start();
                let group_str = if let Some(after) = rest.strip_prefix('{') {
                    if let Some(end) = after.find('}') {
                        let inner = &after[..end];
                        rest = &after[end + 1..];
                        inner
                    } else {
                        break;
                    }
                } else {
                    let tok = rest.split_whitespace().next().unwrap_or("");
                    rest = &rest[tok.len()..];
                    tok
                };
                let clks: Vec<String> = group_str
                    .replace("[get_clocks", "")
                    .replace(']', "")
                    .split_whitespace()
                    .map(|s| s.trim_matches(&['{', '}'][..]).to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !clks.is_empty() {
                    sdc.async_groups.push(clks);
                }
            }
        } else if line.starts_with("set_false_path") {
            let froms = extract_flag_clocks(line, "-from");
            let tos = extract_flag_clocks(line, "-to");
            for f in &froms {
                for t in &tos {
                    sdc.false_paths.push((f.clone(), t.clone()));
                }
            }
        }
    }
    sdc
}

fn extract_flag_val(line: &str, flag: &str) -> Option<String> {
    let pos = line.find(flag)?;
    let rest = line[pos + flag.len()..].trim_start();
    let tok = rest.split_whitespace().next()?;
    Some(tok.trim_matches(&['{', '}'][..]).to_string())
}

fn extract_bracket_arg(line: &str, cmd: &str) -> Option<String> {
    let pos = line.find(cmd)?;
    let rest = line[pos + cmd.len()..].trim_start();
    let end = rest.find(']').unwrap_or(rest.len());
    Some(rest[..end].trim().trim_matches(&['{', '}'][..]).to_string())
}

fn extract_flag_clocks(line: &str, flag: &str) -> Vec<String> {
    let Some(pos) = line.find(flag) else {
        return Vec::new();
    };
    let rest = line[pos + flag.len()..].trim_start();
    if let Some(after) = rest.strip_prefix('[') {
        let Some(end) = after.find(']') else {
            return Vec::new();
        };
        let inner = &after[..end];
        // Skip command name (`get_clocks`, `get_ports`, etc.) and collect all clock tokens.
        inner
            .split_whitespace()
            .skip(1)
            .filter(|t| !t.starts_with('-'))
            .map(|t| t.trim_matches(&['{', '}'][..]).to_string())
            .filter(|t| !t.is_empty())
            .collect()
    } else if let Some(after) = rest.strip_prefix('{') {
        let Some(end) = after.find('}') else {
            return Vec::new();
        };
        after[..end]
            .split_whitespace()
            .map(|t| t.to_string())
            .filter(|t| !t.is_empty())
            .collect()
    } else {
        rest.split_whitespace()
            .next()
            .map(|t| vec![t.trim_matches(&['{', '}'][..]).to_string()])
            .unwrap_or_default()
    }
}

/// Formal DMUX / handshake CDC data-stability check specification:
/// proves that whenever `en_sig` is asserted, `data_sig` remains stable (`data == $past(data)`).
#[derive(Debug, Clone)]
pub struct CdcDmuxCheck {
    pub en_sig: String,
    pub data_sig: String,
}

#[derive(Debug, Clone)]
pub struct DmuxResult {
    pub en_sig: String,
    pub data_sig: String,
    pub status: GrayStatus,
}

#[derive(Debug, Clone)]
pub struct CdcConfig {
    /// Signals that should be formally verified to be Gray-coded (`popcount(s ^ $past(s)) <= 1`).
    pub gray_signals: Vec<String>,
    /// Optional formal DMUX / handshake data-stability protocol checks (`en => $stable(data)`).
    pub dmux_checks: Vec<CdcDmuxCheck>,
    /// Optional SDC timing/clock-group/false-path constraints.
    pub sdc: Option<SdcConstraints>,
    pub depth: usize,
    pub solver: String,
    pub use_pdr: bool,
}

impl Default for CdcConfig {
    fn default() -> Self {
        Self {
            gray_signals: Vec::new(),
            dmux_checks: Vec::new(),
            sdc: None,
            depth: 15,
            solver: "z3".to_string(),
            use_pdr: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CdcSeverity {
    Error,
    Warning,
    Safe,
}

#[derive(Debug, Clone)]
pub struct CdcFinding {
    pub severity: CdcSeverity,
    pub kind: String,
    pub src_signal: String,
    pub src_domain: String,
    pub dst_signal: String,
    pub dst_domain: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub enum GrayStatus {
    Proved,
    Fail { step: usize, trace: Vec<TraceFrame> },
    Unknown,
}

#[derive(Debug, Clone)]
pub struct GrayResult {
    pub signal: String,
    pub status: GrayStatus,
}

#[derive(Debug, Clone)]
pub struct CdcReport {
    pub clock_domains: Vec<String>,
    pub findings: Vec<CdcFinding>,
    pub gray_results: Vec<GrayResult>,
    pub dmux_results: Vec<DmuxResult>,
}

/// Questa CDC / RDC equivalent:
/// - Structural clock-domain crossing (CDC) analyzer: detects unsynchronized single-bit crossings,
///   multi-bit unsynchronized crossings, combinational logic in CDC paths, 2-FF synchronizers,
///   and CDC reconvergence.
/// - Structural reset-domain crossing (RDC) analyzer: detects async-reset FFs feeding non-async-reset
///   or differently-reset FFs.
/// - Formal Gray-code protocol verification (`$countones(sig ^ $past(sig)) <= 1`).
///
/// NOTE: Pass the raw elaborated `Module` BEFORE `clk2fflogic` and `async2sync` so every `Ff`
/// retains its exact `ClockSpec` and `AsyncReset`.
pub fn normalize_cdc_aliases(raw: &Module) -> Module {
    let mut m = raw.clone();
    // Normalize FF signals, clock nets, and async-reset signal aliases to their canonical
    // top-level drivers so hierarchical submodule port aliases (e.g., `u_sync.dst_clk`) do not
    // create phantom clock/reset domains.
    for idx in 0..m.ffs.len() {
        let sig_res = vf_ir::passes::resolve_signal_alias(&m, m.ffs[idx].signal);
        m.ffs[idx].signal = sig_res;
        if let Some(mut c) = m.ffs[idx].clock {
            c.signal = vf_ir::passes::resolve_signal_alias(&m, c.signal);
            m.ffs[idx].clock = Some(c);
        }
        if let Some(ar) = m.ffs[idx].async_reset.clone() {
            let new_cond = resolve_expr_sig_aliases(&mut m, ar.cond);
            if let Some(ref mut ar_mut) = m.ffs[idx].async_reset {
                ar_mut.cond = new_cond;
            }
        }
    }
    for idx in 0..m.mem_writes.len() {
        if let Some(mut c) = m.mem_writes[idx].clock {
            c.signal = vf_ir::passes::resolve_signal_alias(&m, c.signal);
            m.mem_writes[idx].clock = Some(c);
        }
    }
    m
}

fn resolve_expr_sig_aliases(m: &mut Module, expr: ExprId) -> ExprId {
    let node = m.expr(expr).clone();
    match node.kind {
        ExprKind::Signal(s) => {
            let root = vf_ir::passes::resolve_signal_alias(m, s);
            if root == s {
                expr
            } else {
                m.sig_expr(root)
            }
        }
        ExprKind::Not(a) => {
            let na = resolve_expr_sig_aliases(m, a);
            if na == a { expr } else { m.not(na) }
        }
        ExprKind::Eq(a, b) => {
            let na = resolve_expr_sig_aliases(m, a);
            let nb = resolve_expr_sig_aliases(m, b);
            if na == a && nb == b { expr } else { m.intern(node.width, ExprKind::Eq(na, nb)) }
        }
        ExprKind::Ne(a, b) => {
            let na = resolve_expr_sig_aliases(m, a);
            let nb = resolve_expr_sig_aliases(m, b);
            if na == a && nb == b { expr } else { m.intern(node.width, ExprKind::Ne(na, nb)) }
        }
        ExprKind::And(a, b) => {
            let na = resolve_expr_sig_aliases(m, a);
            let nb = resolve_expr_sig_aliases(m, b);
            if na == a && nb == b { expr } else { m.intern(node.width, ExprKind::And(na, nb)) }
        }
        ExprKind::Or(a, b) => {
            let na = resolve_expr_sig_aliases(m, a);
            let nb = resolve_expr_sig_aliases(m, b);
            if na == a && nb == b { expr } else { m.intern(node.width, ExprKind::Or(na, nb)) }
        }
        _ => expr,
    }
}

pub fn run_cdc_analysis(raw_in: &Module, cfg: &CdcConfig) -> Result<CdcReport> {
    let raw_norm = normalize_cdc_aliases(raw_in);
    let raw = &raw_norm;
    let mut domains_set: HashSet<ClockSpec> = HashSet::new();
    let mut ff_by_sig: HashMap<SignalId, &Ff> = HashMap::new();
    for ff in &raw.ffs {
        ff_by_sig.insert(ff.signal, ff);
        if let Some(c) = ff.clock {
            domains_set.insert(c);
        }
    }

    let mut clock_domains: Vec<String> = domains_set
        .iter()
        .map(|c| fmt_domain(raw, Some(*c)))
        .collect();
    clock_domains.sort();

    let comb_map: HashMap<SignalId, ExprId> = raw
        .comb
        .iter()
        .map(|c| (c.signal, c.value))
        .collect();

    // Precompute fanout FFs for each FF signal so we can recognize 2-FF synchronizer chains!
    let mut ff_fanin_info: HashMap<SignalId, Vec<(SignalId, bool)>> = HashMap::new();
    for ff in &raw.ffs {
        let deps = collect_source_ffs(raw, &ff_by_sig, &comb_map, ff.next);
        ff_fanin_info.insert(ff.signal, deps);
    }

    // Identify 1-bit first-stage synchronizer FFs:
    // `sync1` has clock C_dst, width == 1, depends directly (no comb gates) on a single foreign FF `src`,
    // and ONLY feeds a second-stage FF `sync2` in the same clock domain C_dst (with no comb gates).
    let mut direct_ff_consumers: HashMap<SignalId, Vec<(SignalId, bool)>> = HashMap::new();
    for (&dst_sig, deps) in &ff_fanin_info {
        for &(src_sig, has_comb) in deps {
            direct_ff_consumers
                .entry(src_sig)
                .or_default()
                .push((dst_sig, has_comb));
        }
    }

    let mut is_sync_stage1: HashSet<SignalId> = HashSet::new();
    let mut sync_stage2_origin: HashMap<SignalId, ClockSpec> = HashMap::new();

    for ff in &raw.ffs {
        let Some(dst_clk) = ff.clock else { continue };
        if raw.signal(ff.signal).width != 1 {
            continue;
        }
        let deps = &ff_fanin_info[&ff.signal];
        if deps.len() == 1 && !deps[0].1 {
            let src_sig = deps[0].0;
            if let Some(src_ff) = ff_by_sig.get(&src_sig) {
                if src_ff.clock != ff.clock && raw.signal(src_sig).width == 1 {
                    // Check consumers of `ff.signal`: all FF consumers must be in `dst_clk` with no comb logic,
                    // at least one such stage-2 FF must exist, AND `ff.signal` must NOT leak directly to a
                    // primary output or non-FF combinational output!
                    let leaks_to_output = raw.signal(ff.signal).kind == vf_ir::SignalKind::Output
                        || raw.comb.iter().any(|ca| {
                            raw.signal(ca.signal).kind == vf_ir::SignalKind::Output
                                && expr_uses_signal(raw, ca.value, ff.signal)
                        });
                    if !leaks_to_output {
                        if let Some(consumers) = direct_ff_consumers.get(&ff.signal) {
                            let valid_stage2 = !consumers.is_empty()
                                && consumers.iter().all(|&(c_sig, c_comb)| {
                                    !c_comb
                                        && ff_by_sig
                                            .get(&c_sig)
                                            .map(|cf| cf.clock == Some(dst_clk))
                                            .unwrap_or(false)
                                });
                            if valid_stage2 {
                                is_sync_stage1.insert(ff.signal);
                                if let Some(sc) = src_ff.clock {
                                    for &(c_sig, _) in consumers {
                                        sync_stage2_origin.insert(c_sig, sc);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut findings = Vec::new();
    let gray_set: HashSet<&str> = cfg.gray_signals.iter().map(String::as_str).collect();

    // 1. CDC crossings & RDC crossings.
    for dst_ff in &raw.ffs {
        let dst_name = &raw.signal(dst_ff.signal).name;
        let dst_dom = fmt_domain(raw, dst_ff.clock);
        let deps = &ff_fanin_info[&dst_ff.signal];

        // Track synchronized sources feeding this FF for reconvergence check.
        let mut sync_sources_by_domain: HashMap<ClockSpec, Vec<String>> = HashMap::new();

        for &(src_sig, has_comb) in deps {
            if src_sig == dst_ff.signal {
                continue;
            }
            let Some(src_ff) = ff_by_sig.get(&src_sig) else {
                continue;
            };
            let src_name = &raw.signal(src_sig).name;
            let src_dom = fmt_domain(raw, src_ff.clock);

            // Check CDC reconvergence (multiple 2-FF synchronized signals from the same foreign clock).
            if let Some(&orig_clk) = sync_stage2_origin.get(&src_sig) {
                sync_sources_by_domain
                    .entry(orig_clk)
                    .or_default()
                    .push(src_name.clone());
            }

            // CDC check: different clocks.
            if src_ff.clock.is_some() && dst_ff.clock.is_some() && src_ff.clock != dst_ff.clock {
                let sc = src_ff.clock.unwrap();
                let dc = dst_ff.clock.unwrap();
                if sc.signal == dc.signal && sc.edge != dc.edge {
                    // Same clock signal on opposite edges (half-cycle synchronous path, not async CDC).
                    findings.push(CdcFinding {
                        severity: CdcSeverity::Warning,
                        kind: "same_clock_opposite_edge".into(),
                        src_signal: src_name.clone(),
                        src_domain: src_dom.clone(),
                        dst_signal: dst_name.clone(),
                        dst_domain: dst_dom.clone(),
                        detail: "half-cycle path between posedge and negedge of the same clock".into(),
                    });
                    continue;
                }
                let src_clk_name = &raw.signal(sc.signal).name;
                let dst_clk_name = &raw.signal(dc.signal).name;
                let sdc_waived = cfg
                    .sdc
                    .as_ref()
                    .map(|s| s.is_false_path(src_clk_name, dst_clk_name))
                    .unwrap_or(false);
                let w = raw.signal(src_sig).width;
                if is_sync_stage1.contains(&dst_ff.signal) {
                    findings.push(CdcFinding {
                        severity: CdcSeverity::Safe,
                        kind: "synchronized_cdc".into(),
                        src_signal: src_name.clone(),
                        src_domain: src_dom.clone(),
                        dst_signal: dst_name.clone(),
                        dst_domain: dst_dom.clone(),
                        detail: "1-bit crossing protected by 2-FF synchronizer".into(),
                    });
                } else if w > 1 && gray_set.contains(src_name.as_str()) && !has_comb {
                    findings.push(CdcFinding {
                        severity: CdcSeverity::Safe,
                        kind: "gray_coded_cdc".into(),
                        src_signal: src_name.clone(),
                        src_domain: src_dom.clone(),
                        dst_signal: dst_name.clone(),
                        dst_domain: dst_dom.clone(),
                        detail: format!(
                            "{w}-bit crossing flagged as Gray-coded (checked formally below)"
                        ),
                    });
                } else if sdc_waived {
                    findings.push(CdcFinding {
                        severity: CdcSeverity::Safe,
                        kind: "sdc_waived_cdc".into(),
                        src_signal: src_name.clone(),
                        src_domain: src_dom.clone(),
                        dst_signal: dst_name.clone(),
                        dst_domain: dst_dom.clone(),
                        detail: format!(
                            "waived by SDC set_false_path ({src_clk_name} -> {dst_clk_name})"
                        ),
                    });
                } else if w > 1 {
                    findings.push(CdcFinding {
                        severity: CdcSeverity::Error,
                        kind: "multi_bit_cdc".into(),
                        src_signal: src_name.clone(),
                        src_domain: src_dom.clone(),
                        dst_signal: dst_name.clone(),
                        dst_domain: dst_dom.clone(),
                        detail: format!(
                            "{w}-bit bus crosses clock domains without Gray-code/handshake sync"
                        ),
                    });
                } else if has_comb {
                    findings.push(CdcFinding {
                        severity: CdcSeverity::Error,
                        kind: "comb_logic_cdc".into(),
                        src_signal: src_name.clone(),
                        src_domain: src_dom.clone(),
                        dst_signal: dst_name.clone(),
                        dst_domain: dst_dom.clone(),
                        detail: "combinational logic on CDC path causes glitch/metastability hazard"
                            .into(),
                    });
                } else {
                    findings.push(CdcFinding {
                        severity: CdcSeverity::Error,
                        kind: "unsynchronized_cdc".into(),
                        src_signal: src_name.clone(),
                        src_domain: src_dom.clone(),
                        dst_signal: dst_name.clone(),
                        dst_domain: dst_dom.clone(),
                        detail: "1-bit CDC crossing lacks 2-FF synchronizer".into(),
                    });
                }
            }

            // RDC check: source FF has async reset, destination FF has different or no async reset.
            if let Some(src_ar) = &src_ff.async_reset {
                let same_reset = dst_ff
                    .async_reset
                    .as_ref()
                    .map(|dar| dar.cond == src_ar.cond)
                    .unwrap_or(false);
                if !same_reset {
                    findings.push(CdcFinding {
                        severity: CdcSeverity::Warning,
                        kind: "rdc_crossing".into(),
                        src_signal: src_name.clone(),
                        src_domain: src_dom,
                        dst_signal: dst_name.clone(),
                        dst_domain: dst_dom.clone(),
                        detail: "async-reset FF drives FF without matching async reset (RDC hazard)"
                            .into(),
                    });
                }
            }
        }

        for (orig_clk, srcs) in sync_sources_by_domain {
            if srcs.len() >= 2 {
                findings.push(CdcFinding {
                    severity: CdcSeverity::Warning,
                    kind: "cdc_reconvergence".into(),
                    src_signal: srcs.join(", "),
                    src_domain: fmt_domain(raw, Some(orig_clk)),
                    dst_signal: dst_name.clone(),
                    dst_domain: dst_dom.clone(),
                    detail: format!(
                        "{} independently synchronized signals reconverge (coherency hazard)",
                        srcs.len()
                    ),
                });
            }
        }
    }

    // 2. Formal Gray-code checks (`popcount(sig ^ $past(sig)) <= 1`) & DMUX stability checks.
    let mut gray_results = Vec::new();
    let mut dmux_results = Vec::new();
    if !cfg.gray_signals.is_empty() || !cfg.dmux_checks.is_empty() {
        let mut prepared = raw.clone();
        if vf_ir::passes::has_multiple_clocks(&prepared) {
            vf_ir::passes::clk2fflogic(&mut prepared);
        } else {
            vf_ir::passes::sync_single_clock_props(&mut prepared);
        }
        if prepared.ffs.iter().any(|f| f.async_reset.is_some()) {
            vf_ir::passes::async2sync(&mut prepared);
        }
        for sig_name in &cfg.gray_signals {
            let status = verify_gray_code(&prepared, sig_name, cfg)?;
            gray_results.push(GrayResult {
                signal: sig_name.clone(),
                status,
            });
        }
        for dmux in &cfg.dmux_checks {
            let status = verify_dmux_stability(&prepared, &dmux.en_sig, &dmux.data_sig, cfg)?;
            dmux_results.push(DmuxResult {
                en_sig: dmux.en_sig.clone(),
                data_sig: dmux.data_sig.clone(),
                status,
            });
        }
    }

    Ok(CdcReport {
        clock_domains,
        findings,
        gray_results,
        dmux_results,
    })
}

fn fmt_domain(m: &Module, clk: Option<ClockSpec>) -> String {
    match clk {
        Some(c) => {
            let edge = match c.edge {
                ClockEdge::PosEdge => "posedge",
                ClockEdge::NegEdge => "negedge",
            };
            format!("{edge} {}", m.signal(c.signal).name)
        }
        None => "implicit_clk".to_string(),
    }
}

/// Walk `expr` backwards through combinational wires to find all source FFs and whether
/// any combinational operator lies on the path (`has_comb`).
fn collect_source_ffs(
    m: &Module,
    ff_by_sig: &HashMap<SignalId, &Ff>,
    comb_map: &HashMap<SignalId, ExprId>,
    root: ExprId,
) -> Vec<(SignalId, bool)> {
    let mut result: HashMap<SignalId, bool> = HashMap::new();
    let mut visited_expr: HashSet<(ExprId, bool)> = HashSet::new();
    let mut stack: Vec<(ExprId, bool)> = vec![(root, false)];

    while let Some((eid, has_comb)) = stack.pop() {
        if !visited_expr.insert((eid, has_comb)) {
            continue;
        }
        match &m.expr(eid).kind {
            ExprKind::Const(_) => {}
            ExprKind::Signal(sid) => {
                if ff_by_sig.contains_key(sid) {
                    result
                        .entry(*sid)
                        .and_modify(|v| *v |= has_comb)
                        .or_insert(has_comb);
                } else if let Some(&rhs) = comb_map.get(sid) {
                    stack.push((rhs, has_comb));
                }
            }
            ExprKind::Not(a)
            | ExprKind::Neg(a)
            | ExprKind::RedAnd(a)
            | ExprKind::RedOr(a)
            | ExprKind::RedXor(a) => stack.push((*a, true)),
            ExprKind::Zext { expr, .. }
            | ExprKind::Sext { expr, .. }
            | ExprKind::Slice { expr, .. } => stack.push((*expr, has_comb)),
            ExprKind::Concat(parts) => {
                for &p in parts {
                    stack.push((p, true));
                }
            }
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => {
                // Allow standard synchronous-reset mux (`if (rst) sync1 <= 0; else sync1 <= src;`)
                // on a 2-FF synchronizer without falsely flagging `comb_logic_cdc`.
                let is_const_reset_mux = matches!(m.expr(*then_val).kind, ExprKind::Const(_))
                    || matches!(m.expr(*else_val).kind, ExprKind::Const(_));
                if is_const_reset_mux {
                    if !matches!(m.expr(*then_val).kind, ExprKind::Const(_)) {
                        stack.push((*then_val, has_comb));
                    }
                    if !matches!(m.expr(*else_val).kind, ExprKind::Const(_)) {
                        stack.push((*else_val, has_comb));
                    }
                } else {
                    stack.push((*cond, true));
                    stack.push((*then_val, true));
                    stack.push((*else_val, true));
                }
            }
            ExprKind::MemRead { addr, .. } => stack.push((*addr, true)),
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
                stack.push((*a, true));
                stack.push((*b, true));
            }
        }
    }

    let mut v: Vec<(SignalId, bool)> = result.into_iter().collect();
    v.sort_by_key(|(s, _)| s.0);
    v
}

fn expr_uses_signal(m: &Module, root: ExprId, target: SignalId) -> bool {
    let mut stack = vec![root];
    let mut visited = HashSet::new();
    while let Some(eid) = stack.pop() {
        if !visited.insert(eid) {
            continue;
        }
        match &m.expr(eid).kind {
            ExprKind::Signal(s) if *s == target => return true,
            ExprKind::Signal(_) | ExprKind::Const(_) => {}
            ExprKind::Not(a)
            | ExprKind::Neg(a)
            | ExprKind::RedAnd(a)
            | ExprKind::RedOr(a)
            | ExprKind::RedXor(a)
            | ExprKind::Slice { expr: a, .. }
            | ExprKind::Zext { expr: a, .. }
            | ExprKind::Sext { expr: a, .. }
            | ExprKind::MemRead { addr: a, .. } => stack.push(*a),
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
            ExprKind::Concat(parts) => stack.extend(parts.iter().copied()),
        }
    }
    false
}

/// Formally verify that `sig_name` changes by at most 1 bit per cycle: `(diff & (diff - 1)) == 0`.
fn verify_gray_code(base: &Module, sig_name: &str, cfg: &CdcConfig) -> Result<GrayStatus> {
    let mut m = base.clone();
    m.properties.retain(|p| p.kind == PropertyKind::Assume);

    let sig = m
        .find_signal(sig_name)
        .ok_or_else(|| anyhow!("cdc gray-code signal '{sig_name}' not found"))?;
    let w = m.signal(sig).width;
    let cur = m.sig_expr(sig);

    let prev_sig = m.add_signal(format!("$gray_prev_{sig_name}"), w, false, SignalKind::Reg);
    m.ffs.push(Ff {
        signal: prev_sig,
        next: cur,
        init: None,
        clock: None,
        async_reset: None,
    });
    let prev = m.sig_expr(prev_sig);

    let valid_sig = m.add_signal("$gray_valid", 1, false, SignalKind::Reg);
    m.signal_mut(valid_sig).init = Some(ConstBits::zero(1));
    let one_b = m.c_bool(true);
    // Mask hardware reset cycles so resetting a multi-bit Gray pointer to 0 isn't falsely flagged!
    let mut not_rst = one_b;
    for cand in [
        "rst", "rst_n", "rst_i", "rst_ni", "reset", "reset_n", "resetn", "wr_rst", "wr_rst_n",
        "rd_rst", "rd_rst_n", "aresetn", "presetn",
    ] {
        if let Some(rsid) = m.find_signal(cand) {
            if m.signal(rsid).kind == SignalKind::Input && m.signal(rsid).width == 1 {
                let low = cand.ends_with("_n") || cand.ends_with("_ni") || cand.ends_with("resetn");
                let re = m.sig_expr(rsid);
                let ok = if low { re } else { m.logic_not(re) };
                not_rst = m.logic_and(not_rst, ok);
            }
        }
    }
    m.ffs.push(Ff {
        signal: valid_sig,
        next: not_rst,
        init: Some(ConstBits::zero(1)),
        clock: None,
        async_reset: None,
    });
    let valid_e = m.sig_expr(valid_sig);
    let en = m.logic_and(valid_e, not_rst);

    // At most 1 bit changed iff `diff & (diff - 1) == 0` where `diff = cur ^ prev`!
    let diff = m.intern(w, ExprKind::Xor(cur, prev));
    let one = m.c_u64(w, 1);
    let diff_m1 = m.intern(w, ExprKind::Sub(diff, one));
    let masked = m.intern(w, ExprKind::And(diff, diff_m1));
    let zero = m.c_bits(ConstBits::zero(w));
    let onehot0 = m.eq(masked, zero, false);

    m.properties.push(Property {
        name: format!("gray_code_{sig_name}"),
        kind: PropertyKind::Assert,
        cond: onehot0,
        en,
        source: None,
    });
    vf_ir::passes::coi_prune(&mut m);

    match run_kinduction(
        &m,
        &ProveConfig {
            max_k: cfg.depth.min(8),
            solver: cfg.solver.clone(),
        },
    )? {
        ProveOutcome::Proved { .. } => Ok(GrayStatus::Proved),
        ProveOutcome::Fail { step, trace, .. } => Ok(GrayStatus::Fail { step, trace }),
        ProveOutcome::AssumptionsUnsat { .. } => Ok(GrayStatus::Unknown),
        ProveOutcome::Unknown { .. } if cfg.use_pdr => match run_pdr(
            &m,
            &PdrConfig {
                smt_solver: cfg.solver.clone(),
                ..Default::default()
            },
        ) {
            Ok(ProveOutcome::Proved { .. }) => Ok(GrayStatus::Proved),
            Ok(ProveOutcome::Fail { step, trace, .. }) => Ok(GrayStatus::Fail { step, trace }),
            _ => Ok(GrayStatus::Unknown),
        },
        ProveOutcome::Unknown { .. } => Ok(GrayStatus::Unknown),
    }
}

/// Formal Questa CDC DMUX / handshake data-stability protocol check:
/// proves that whenever qualifier `en_sig` is asserted (after reset), `data_sig` stays stable
/// (`data_sig == $past(data_sig)`) across the capture edge so multi-bit CDC data cannot glitch!
fn verify_dmux_stability(
    base: &Module,
    en_sig_name: &str,
    data_sig_name: &str,
    cfg: &CdcConfig,
) -> Result<GrayStatus> {
    let mut m = base.clone();
    m.properties.retain(|p| p.kind == PropertyKind::Assume);

    let en_sid = m
        .find_signal(en_sig_name)
        .ok_or_else(|| anyhow!("cdc dmux qualifier signal '{en_sig_name}' not found"))?;
    let data_sid = m
        .find_signal(data_sig_name)
        .ok_or_else(|| anyhow!("cdc dmux data signal '{data_sig_name}' not found"))?;
    let w = m.signal(data_sid).width;
    let cur_data = m.sig_expr(data_sid);
    let en_raw = m.sig_expr(en_sid);
    let en_b = m.to_bool(en_raw);

    let prev_data_sig = m.add_signal(format!("$dmux_prev_{data_sig_name}"), w, false, SignalKind::Reg);
    m.ffs.push(Ff {
        signal: prev_data_sig,
        next: cur_data,
        init: None,
        clock: None,
        async_reset: None,
    });
    let prev_data = m.sig_expr(prev_data_sig);

    let valid_sig = m.add_signal("$dmux_valid", 1, false, SignalKind::Reg);
    m.signal_mut(valid_sig).init = Some(ConstBits::zero(1));
    let one_b = m.c_bool(true);
    let mut not_rst = one_b;
    for cand in [
        "rst", "rst_n", "rst_i", "rst_ni", "reset", "reset_n", "resetn", "aresetn", "presetn",
    ] {
        if let Some(rsid) = m.find_signal(cand) {
            if m.signal(rsid).kind == SignalKind::Input && m.signal(rsid).width == 1 {
                let low = cand.ends_with("_n") || cand.ends_with("_ni") || cand.ends_with("resetn");
                let re = m.sig_expr(rsid);
                let ok = if low { re } else { m.logic_not(re) };
                not_rst = m.logic_and(not_rst, ok);
            }
        }
    }
    m.ffs.push(Ff {
        signal: valid_sig,
        next: not_rst,
        init: Some(ConstBits::zero(1)),
        clock: None,
        async_reset: None,
    });
    let valid_e = m.sig_expr(valid_sig);
    let g1 = m.logic_and(valid_e, not_rst);
    let en = m.logic_and(g1, en_b);
    let stable = m.eq(cur_data, prev_data, false);

    m.properties.push(Property {
        name: format!("dmux_stable_{en_sig_name}_{data_sig_name}"),
        kind: PropertyKind::Assert,
        cond: stable,
        en,
        source: None,
    });
    vf_ir::passes::coi_prune(&mut m);

    match run_kinduction(
        &m,
        &ProveConfig {
            max_k: cfg.depth.min(8),
            solver: cfg.solver.clone(),
        },
    )? {
        ProveOutcome::Proved { .. } => Ok(GrayStatus::Proved),
        ProveOutcome::Fail { step, trace, .. } => Ok(GrayStatus::Fail { step, trace }),
        ProveOutcome::AssumptionsUnsat { .. } => Ok(GrayStatus::Unknown),
        ProveOutcome::Unknown { .. } if cfg.use_pdr => match run_pdr(
            &m,
            &PdrConfig {
                smt_solver: cfg.solver.clone(),
                ..Default::default()
            },
        ) {
            Ok(ProveOutcome::Proved { .. }) => Ok(GrayStatus::Proved),
            Ok(ProveOutcome::Fail { step, trace, .. }) => Ok(GrayStatus::Fail { step, trace }),
            _ => Ok(GrayStatus::Unknown),
        },
        ProveOutcome::Unknown { .. } => Ok(GrayStatus::Unknown),
    }
}
