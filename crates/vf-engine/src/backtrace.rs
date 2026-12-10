use serde::Serialize;
use std::collections::{HashMap, HashSet};
use vf_ir::{Module, PropertyKind, SignalKind};
use vf_smt::solver::TraceFrame;

#[derive(Debug, Clone, Serialize)]
pub struct BacktraceEvent {
    pub cycle: usize,
    pub signal: String,
    pub role: &'static str,
    pub prev_val: Option<String>,
    pub new_val: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CexBacktrace {
    pub property: String,
    pub failing_cycle: usize,
    pub coi_signals: Vec<String>,
    pub events: Vec<BacktraceEvent>,
}

/// Questa PropCheck Root-Cause Counterexample Backtrace:
/// Computes the Cone-of-Influence (COI) of the failing assertion and extracts the minimal causal
/// chain of COI signal transitions leading up to the failure cycle.
pub fn compute_cex_backtrace(
    m: &Module,
    failed_prop: Option<&str>,
    trace: &[TraceFrame],
) -> CexBacktrace {
    compute_cex_backtrace_at(m, failed_prop, trace, None)
}

/// Variant of [`compute_cex_backtrace`] accepting an explicit `failing_cycle` (accurate when `append > 0`).
pub fn compute_cex_backtrace_at(
    m: &Module,
    failed_prop: Option<&str>,
    trace: &[TraceFrame],
    explicit_failing_cycle: Option<usize>,
) -> CexBacktrace {
    let failing_cycle = explicit_failing_cycle
        .map(|c| c.min(trace.len().saturating_sub(1)))
        .unwrap_or_else(|| trace.len().saturating_sub(1));
    let prop_name = failed_prop.unwrap_or("assertion").to_string();

    // Build a COI-pruned view focused specifically on the failing property (if known).
    let mut sub = m.clone();
    if let Some(target_name) = failed_prop {
        sub.properties
            .retain(|p| p.kind == PropertyKind::Assume || p.name == target_name);
    }
    vf_ir::passes::coi_prune(&mut sub);

    let ff_set: HashSet<_> = sub.ffs.iter().map(|f| f.signal).collect();

    // Collect only signals actually referenced by the pruned COI (not dead primary inputs!).
    let mut referenced_sigs: HashSet<vf_ir::SignalId> = HashSet::new();
    let mut work: Vec<vf_ir::ExprId> = Vec::new();
    let mut seen_e: HashSet<vf_ir::ExprId> = HashSet::new();
    for p in &sub.properties {
        work.push(p.en);
        work.push(p.cond);
    }
    for ca in &sub.comb {
        referenced_sigs.insert(ca.signal);
        work.push(ca.value);
    }
    for ff in &sub.ffs {
        referenced_sigs.insert(ff.signal);
        work.push(ff.next);
    }
    for mw in sub.mem_writes.iter().chain(sub.comb_mem_writes.iter()) {
        work.push(mw.addr);
        work.push(mw.data);
        work.push(mw.enable);
    }
    while let Some(eid) = work.pop() {
        if !seen_e.insert(eid) {
            continue;
        }
        match &sub.expr(eid).kind {
            vf_ir::ExprKind::Signal(s) => {
                referenced_sigs.insert(*s);
            }
            vf_ir::ExprKind::Const(_) => {}
            vf_ir::ExprKind::Not(a)
            | vf_ir::ExprKind::Neg(a)
            | vf_ir::ExprKind::RedAnd(a)
            | vf_ir::ExprKind::RedOr(a)
            | vf_ir::ExprKind::RedXor(a)
            | vf_ir::ExprKind::Slice { expr: a, .. }
            | vf_ir::ExprKind::Zext { expr: a, .. }
            | vf_ir::ExprKind::Sext { expr: a, .. }
            | vf_ir::ExprKind::MemRead { addr: a, .. } => work.push(*a),
            vf_ir::ExprKind::Add(a, b)
            | vf_ir::ExprKind::Sub(a, b)
            | vf_ir::ExprKind::Mul(a, b)
            | vf_ir::ExprKind::UDiv(a, b)
            | vf_ir::ExprKind::SDiv(a, b)
            | vf_ir::ExprKind::UMod(a, b)
            | vf_ir::ExprKind::SMod(a, b)
            | vf_ir::ExprKind::And(a, b)
            | vf_ir::ExprKind::Or(a, b)
            | vf_ir::ExprKind::Xor(a, b)
            | vf_ir::ExprKind::Shl(a, b)
            | vf_ir::ExprKind::Lshr(a, b)
            | vf_ir::ExprKind::Ashr(a, b)
            | vf_ir::ExprKind::Eq(a, b)
            | vf_ir::ExprKind::Ne(a, b)
            | vf_ir::ExprKind::Ult(a, b)
            | vf_ir::ExprKind::Ule(a, b)
            | vf_ir::ExprKind::Slt(a, b)
            | vf_ir::ExprKind::Sle(a, b) => {
                work.push(*a);
                work.push(*b);
            }
            vf_ir::ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => {
                work.push(*cond);
                work.push(*then_val);
                work.push(*else_val);
            }
            vf_ir::ExprKind::Concat(parts) => work.extend(parts.iter().copied()),
        }
    }

    // Collect all signals referenced by any expression in `sub` (inputs + driven FFs/wires).
    let mut coi_names: HashSet<String> = HashSet::new();
    let mut roles: HashMap<String, &'static str> = HashMap::new();
    for s in &sub.signals {
        if s.name.starts_with('$') || s.is_clock {
            continue;
        }
        let in_coi = referenced_sigs.contains(&s.id);
        if in_coi {
            let role = if ff_set.contains(&s.id) {
                "reg"
            } else {
                match s.kind {
                    SignalKind::Input | SignalKind::AnySeq | SignalKind::AnyConst => "input",
                    SignalKind::Output => "output",
                    SignalKind::Reg => "reg",
                    SignalKind::Wire => "wire",
                }
            };
            coi_names.insert(s.name.clone());
            roles.insert(s.name.clone(), role);
        }
    }

    // Fallback if trace comes from a miter/transformed module whose names differ slightly.
    if coi_names.is_empty() && !trace.is_empty() {
        for (name, _) in &trace[0].values {
            if !name.starts_with('$') {
                coi_names.insert(name.clone());
                roles.insert(name.clone(), "signal");
            }
        }
    }

    let mut coi_list: Vec<String> = coi_names.iter().cloned().collect();
    coi_list.sort();

    // Walk cycles 0..trace.len(), recording COI signal transitions and failing-cycle state.
    let mut events = Vec::new();
    let mut prev_map: HashMap<String, String> = HashMap::new();

    for (t, frame) in trace.iter().enumerate() {
        for (name, bits) in &frame.values {
            if !coi_names.contains(name) {
                continue;
            }
            let val_str = format_val(bits);
            let role = roles.get(name).copied().unwrap_or("signal");
            let source = m
                .signal_by_name
                .get(name)
                .and_then(|&sid| m.signal_source(sid))
                .map(String::from);
            match prev_map.get(name) {
                None => {
                    // Record cycle-0 non-zero inputs/regs or all failing-cycle values when failing_cycle == 0.
                    if t == failing_cycle || (!bits.is_zero() && (role == "input" || role == "reg"))
                    {
                        events.push(BacktraceEvent {
                            cycle: t,
                            signal: name.clone(),
                            role,
                            prev_val: None,
                            new_val: val_str.clone(),
                            source,
                        });
                    }
                }
                Some(prev) if prev != &val_str => {
                    events.push(BacktraceEvent {
                        cycle: t,
                        signal: name.clone(),
                        role,
                        prev_val: Some(prev.clone()),
                        new_val: val_str.clone(),
                        source,
                    });
                }
                _ => {}
            }
            prev_map.insert(name.clone(), val_str);
        }
    }

    // Keep output compact (prioritize events closest to failure if trace is very large).
    if events.len() > 24 {
        let keep_from = events.len() - 24;
        events = events.split_off(keep_from);
    }

    CexBacktrace {
        property: prop_name,
        failing_cycle,
        coi_signals: coi_list,
        events,
    }
}

fn format_val(bits: &vf_ir::ConstBits) -> String {
    if bits.width <= 4 {
        format!("{}'b{}", bits.width, bits.bits)
    } else if let Some(v) = bits.to_u64() {
        format!("0x{v:x}")
    } else {
        format!("{}'b{}", bits.width, bits.bits)
    }
}

impl CexBacktrace {
    pub fn format_text(&self) -> String {
        if self.events.is_empty() {
            return String::new();
        }
        let mut out = format!(
            "  Root-Cause Backtrace ({} failed at cycle {}, {} COI signals):\n",
            self.property,
            self.failing_cycle,
            self.coi_signals.len()
        );
        for ev in &self.events {
            if let Some(prev) = &ev.prev_val {
                out.push_str(&format!(
                    "    [t={}] ({}) {} : {} -> {}\n",
                    ev.cycle, ev.role, ev.signal, prev, ev.new_val
                ));
            } else {
                out.push_str(&format!(
                    "    [t={}] ({}) {} = {}\n",
                    ev.cycle, ev.role, ev.signal, ev.new_val
                ));
            }
        }
        out
    }
}

/// Render a token-efficient Markdown cycle table of COI signals for LLM / coding-agent consumption
/// (avoids sending massive raw VCD dumps into agent context windows).
pub fn format_agent_trace_table(
    m: &Module,
    failed_prop: Option<&str>,
    trace: &[TraceFrame],
    max_signals: usize,
) -> String {
    if trace.is_empty() {
        return String::new();
    }
    let bt = compute_cex_backtrace(m, failed_prop, trace);
    let mut sigs: Vec<String> = if !bt.coi_signals.is_empty() {
        bt.coi_signals
    } else {
        trace[0]
            .values
            .iter()
            .filter(|(n, _)| !n.starts_with('$'))
            .map(|(n, _)| n.clone())
            .collect()
    };
    sigs.truncate(max_signals.max(1));

    let mut out = String::new();
    out.push_str("| cycle |");
    for s in &sigs {
        out.push_str(&format!(" {s} |"));
    }
    out.push('\n');
    out.push_str("|---:|");
    for _ in &sigs {
        out.push_str("---:|");
    }
    out.push('\n');

    for (t, frame) in trace.iter().enumerate() {
        let map: HashMap<&str, &vf_ir::ConstBits> = frame
            .values
            .iter()
            .map(|(k, v)| (k.as_str(), v))
            .collect();
        let mark = if t + 1 == trace.len() { "*" } else { "" };
        out.push_str(&format!("| {t}{mark} |"));
        for s in &sigs {
            let cell = map
                .get(s.as_str())
                .map(|b| format_val(b))
                .unwrap_or_else(|| "-".into());
            out.push_str(&format!(" {cell} |"));
        }
        out.push('\n');
    }
    out
}
