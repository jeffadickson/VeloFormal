use crate::{ExprId, ExprKind, Module, PropertyKind, SignalKind};
use std::fmt::Write;

/// Render a `Module` in a compact RTLIL-inspired human-readable format.
pub fn dump_module(m: &Module) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "module \\{}", m.name);

    for s in &m.signals {
        let kind = match s.kind {
            SignalKind::Input => "input",
            SignalKind::Output => "output",
            SignalKind::Wire => "wire",
            SignalKind::Reg => "reg",
            SignalKind::AnySeq => "anyseq",
            SignalKind::AnyConst => "anyconst",
        };
        let sign = if s.signed { " signed" } else { "" };
        let init = match &s.init {
            Some(c) => format!(" = {}'b{}", c.width, c.bits),
            None => String::new(),
        };
        let _ = writeln!(out, "  {kind} width {}{sign} \\{}{init}", s.width, s.name);
    }

    for mem in &m.memories {
        let _ = writeln!(
            out,
            "  memory width {} size {} addr_width {} \\{}",
            mem.data_width, mem.depth, mem.addr_width, mem.name
        );
        for (addr, val) in &mem.init {
            let _ = writeln!(
                out,
                "  meminit \\{}[{addr}] = {}'b{}",
                mem.name, val.width, val.bits
            );
        }
    }

    for c in &m.comb {
        let _ = writeln!(
            out,
            "  connect \\{} = {}",
            m.signal(c.signal).name,
            fmt_expr(m, c.value)
        );
    }

    for ff in &m.ffs {
        let init = match &ff.init {
            Some(c) => format!(" init {}'b{}", c.width, c.bits),
            None => String::new(),
        };
        let arst = match &ff.async_reset {
            Some(r) => format!(" arst({}, {})", fmt_expr(m, r.cond), fmt_expr(m, r.reset_val)),
            None => String::new(),
        };
        let clk = match &ff.clock {
            Some(c) => format!(" @({:?} \\{})", c.edge, m.signal(c.signal).name),
            None => String::new(),
        };
        let _ = writeln!(
            out,
            "  dff{} \\{} <= {}{init}{arst}",
            clk,
            m.signal(ff.signal).name,
            fmt_expr(m, ff.next)
        );
    }

    for (wi, mw) in m.mem_writes.iter().enumerate() {
        let clk = match &mw.clock {
            Some(c) => format!(" @({:?} \\{})", c.edge, m.signal(c.signal).name),
            None => String::new(),
        };
        let _ = writeln!(
            out,
            "  memwr#{wi}{clk} \\{}[{}] <= {} if {}",
            m.memory(mw.mem).name,
            fmt_expr(m, mw.addr),
            fmt_expr(m, mw.data),
            fmt_expr(m, mw.enable)
        );
    }

    for (wi, mw) in m.comb_mem_writes.iter().enumerate() {
        let _ = writeln!(
            out,
            "  comb_memwr#{wi} \\{}[{}] = {} if {}",
            m.memory(mw.mem).name,
            fmt_expr(m, mw.addr),
            fmt_expr(m, mw.data),
            fmt_expr(m, mw.enable)
        );
    }

    for p in &m.properties {
        let kw = match p.kind {
            PropertyKind::Assert => "assert",
            PropertyKind::Assume => "assume",
            PropertyKind::Cover => "cover",
            PropertyKind::Live => "live",
            PropertyKind::Fair => "fair",
        };
        let pclk = match m.prop_clocks.get(&p.name) {
            Some(c) => format!(" @({:?} \\{})", c.edge, m.signal(c.signal).name),
            None => String::new(),
        };
        let _ = writeln!(
            out,
            "  {kw}{pclk} \"{}\" ({}) en ({})",
            p.name,
            fmt_expr(m, p.cond),
            fmt_expr(m, p.en)
        );
    }

    let _ = writeln!(out, "end");
    out
}

pub fn fmt_expr(m: &Module, id: ExprId) -> String {
    match &m.expr(id).kind {
        ExprKind::Const(c) => format!("{}'b{}", c.width, c.bits),
        ExprKind::Signal(s) => format!("\\{}", m.signal(*s).name),
        ExprKind::Not(a) => format!("(~{})", fmt_expr(m, *a)),
        ExprKind::Neg(a) => format!("(-{})", fmt_expr(m, *a)),
        ExprKind::RedAnd(a) => format!("(&{})", fmt_expr(m, *a)),
        ExprKind::RedOr(a) => format!("(|{})", fmt_expr(m, *a)),
        ExprKind::RedXor(a) => format!("(^{})", fmt_expr(m, *a)),
        ExprKind::Add(a, b) => format!("({} + {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Sub(a, b) => format!("({} - {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Mul(a, b) => format!("({} * {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::UDiv(a, b) => format!("({} /u {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::SDiv(a, b) => format!("({} /s {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::UMod(a, b) => format!("({} %u {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::SMod(a, b) => format!("({} %s {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::And(a, b) => format!("({} & {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Or(a, b) => format!("({} | {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Xor(a, b) => format!("({} ^ {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Shl(a, b) => format!("({} << {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Lshr(a, b) => format!("({} >> {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Ashr(a, b) => format!("({} >>> {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Eq(a, b) => format!("({} == {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Ne(a, b) => format!("({} != {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Ult(a, b) => format!("({} <u {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Ule(a, b) => format!("({} <=u {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Slt(a, b) => format!("({} <s {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Sle(a, b) => format!("({} <=s {})", fmt_expr(m, *a), fmt_expr(m, *b)),
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => format!(
            "({} ? {} : {})",
            fmt_expr(m, *cond),
            fmt_expr(m, *then_val),
            fmt_expr(m, *else_val)
        ),
        ExprKind::Concat(parts) => {
            let s: Vec<_> = parts.iter().map(|&p| fmt_expr(m, p)).collect();
            format!("{{{}}}", s.join(", "))
        }
        ExprKind::Slice { expr, hi, lo } => format!("{}[{hi}:{lo}]", fmt_expr(m, *expr)),
        ExprKind::Zext { expr, width } => format!("zext({}, {width})", fmt_expr(m, *expr)),
        ExprKind::Sext { expr, width } => format!("sext({}, {width})", fmt_expr(m, *expr)),
        ExprKind::MemRead { mem, addr } => {
            format!("\\{}[{}]", m.memory(*mem).name, fmt_expr(m, *addr))
        }
    }
}

fn sv_ident(name: &str) -> String {
    if name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        name.to_string()
    } else {
        format!("\\{name} ")
    }
}

fn sv_range(width: u32) -> String {
    if width <= 1 {
        String::new()
    } else {
        format!("[{}:0] ", width - 1)
    }
}

fn fmt_sv_expr(m: &Module, id: ExprId) -> String {
    let w = m.expr(id).width;
    match &m.expr(id).kind {
        ExprKind::Const(c) => format!("{}'b{}", c.width, c.bits),
        ExprKind::Signal(s) => sv_ident(&m.signal(*s).name),
        ExprKind::Not(a) => format!("(~({}))", fmt_sv_expr(m, *a)),
        ExprKind::Neg(a) => format!("(-({}))", fmt_sv_expr(m, *a)),
        ExprKind::RedAnd(a) => format!("(&({}))", fmt_sv_expr(m, *a)),
        ExprKind::RedOr(a) => format!("(|({}))", fmt_sv_expr(m, *a)),
        ExprKind::RedXor(a) => format!("(^({}))", fmt_sv_expr(m, *a)),
        ExprKind::Add(a, b) => format!("({} + {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Sub(a, b) => format!("({} - {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Mul(a, b) => format!("({} * {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::UDiv(a, b) => format!("({} / {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::SDiv(a, b) => format!(
            "($signed({}) / $signed({}))",
            fmt_sv_expr(m, *a),
            fmt_sv_expr(m, *b)
        ),
        ExprKind::UMod(a, b) => format!("({} % {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::SMod(a, b) => format!(
            "($signed({}) % $signed({}))",
            fmt_sv_expr(m, *a),
            fmt_sv_expr(m, *b)
        ),
        ExprKind::And(a, b) => format!("({} & {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Or(a, b) => format!("({} | {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Xor(a, b) => format!("({} ^ {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Shl(a, b) => format!("({} << {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Lshr(a, b) => format!("({} >> {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Ashr(a, b) => format!(
            "($signed({}) >>> {})",
            fmt_sv_expr(m, *a),
            fmt_sv_expr(m, *b)
        ),
        ExprKind::Eq(a, b) => format!("({} == {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Ne(a, b) => format!("({} != {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Ult(a, b) => format!("({} < {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Ule(a, b) => format!("({} <= {})", fmt_sv_expr(m, *a), fmt_sv_expr(m, *b)),
        ExprKind::Slt(a, b) => format!(
            "($signed({}) < $signed({}))",
            fmt_sv_expr(m, *a),
            fmt_sv_expr(m, *b)
        ),
        ExprKind::Sle(a, b) => format!(
            "($signed({}) <= $signed({}))",
            fmt_sv_expr(m, *a),
            fmt_sv_expr(m, *b)
        ),
        ExprKind::Mux {
            cond,
            then_val,
            else_val,
        } => format!(
            "({} ? {} : {})",
            fmt_sv_expr(m, *cond),
            fmt_sv_expr(m, *then_val),
            fmt_sv_expr(m, *else_val)
        ),
        ExprKind::Concat(parts) => {
            let s: Vec<_> = parts.iter().map(|&p| fmt_sv_expr(m, p)).collect();
            format!("{{{}}}", s.join(", "))
        }
        ExprKind::Slice { expr, hi, lo } => {
            let inner = fmt_sv_expr(m, *expr);
            if *hi == *lo {
                format!("((({inner}) >> {lo}) & 1'b1)")
            } else {
                let sw = hi - lo + 1;
                let mask = if sw >= 64 {
                    format!("{{{sw}{{1'b1}}}}")
                } else {
                    format!("{sw}'h{:x}", (1u64 << sw) - 1)
                };
                format!("((({inner}) >> {lo}) & {mask})")
            }
        }
        ExprKind::Zext { expr, width } => {
            let src_w = m.expr(*expr).width;
            if *width > src_w {
                format!("{{{}'b0, {}}}", width - src_w, fmt_sv_expr(m, *expr))
            } else {
                fmt_sv_expr(m, *expr)
            }
        }
        ExprKind::Sext { expr, width } => {
            let src_w = m.expr(*expr).width;
            if *width > src_w {
                let inner = fmt_sv_expr(m, *expr);
                let pad = width - src_w;
                let msb = src_w - 1;
                format!("{{{{{pad}{{((({inner}) >> {msb}) & 1'b1)}}}}, {inner}}}")
            } else {
                fmt_sv_expr(m, *expr)
            }
        }
        ExprKind::MemRead { mem, addr } => {
            let _ = w;
            format!("{}[{}]", sv_ident(&m.memory(*mem).name), fmt_sv_expr(m, *addr))
        }
    }
}

/// Emit a synthesizable SystemVerilog representation of `m` (e.g. for hybrid simulation
/// testbenches during mutation testing).
pub fn emit_verilog(m: &Module) -> String {
    let mut out = String::new();
    let ports: Vec<_> = m
        .signals
        .iter()
        .filter(|s| matches!(s.kind, SignalKind::Input | SignalKind::Output))
        .collect();

    let _ = writeln!(out, "module {} (", sv_ident(&m.name));
    for (i, s) in ports.iter().enumerate() {
        let dir = if s.kind == SignalKind::Input {
            "input"
        } else {
            "output"
        };
        let sign = if s.signed { "signed " } else { "" };
        let comma = if i + 1 < ports.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "    {dir} logic {sign}{}{}{comma}",
            sv_range(s.width),
            sv_ident(&s.name)
        );
    }
    let _ = writeln!(out, ");");

    for s in &m.signals {
        if matches!(s.kind, SignalKind::Input | SignalKind::Output) {
            continue;
        }
        let sign = if s.signed { "signed " } else { "" };
        let _ = writeln!(
            out,
            "    logic {sign}{}{};",
            sv_range(s.width),
            sv_ident(&s.name)
        );
    }

    for mem in &m.memories {
        let _ = writeln!(
            out,
            "    logic {} {} [0:{}];",
            sv_range(mem.data_width),
            sv_ident(&mem.name),
            mem.depth.saturating_sub(1)
        );
    }

    // Initial values for FFs / signals with explicit init.
    let mut has_init = false;
    for ff in &m.ffs {
        if ff.init.is_some() {
            has_init = true;
            break;
        }
    }
    if has_init {
        let _ = writeln!(out, "    initial begin");
        for ff in &m.ffs {
            if let Some(c) = &ff.init {
                let _ = writeln!(
                    out,
                    "        {} = {}'b{};",
                    sv_ident(&m.signal(ff.signal).name),
                    c.width,
                    c.bits
                );
            }
        }
        let _ = writeln!(out, "    end");
    }

    for ca in &m.comb {
        let _ = writeln!(
            out,
            "    assign {} = {};",
            sv_ident(&m.signal(ca.signal).name),
            fmt_sv_expr(m, ca.value)
        );
    }

    // Determine fallback clock signal name if an FF has no explicit ClockSpec.
    let default_clk = m
        .signals
        .iter()
        .find(|s| s.is_clock)
        .or_else(|| {
            m.signals
                .iter()
                .find(|s| s.kind == SignalKind::Input && s.name.to_ascii_lowercase().contains("clk"))
        })
        .map(|s| sv_ident(&s.name))
        .unwrap_or_else(|| "clk".to_string());

    for ff in &m.ffs {
        let clk_edge = match ff.clock {
            Some(c) => {
                let edge = match c.edge {
                    crate::ClockEdge::PosEdge => "posedge",
                    crate::ClockEdge::NegEdge => "negedge",
                };
                format!("{edge} {}", sv_ident(&m.signal(c.signal).name))
            }
            None => format!("posedge {default_clk}"),
        };
        let sig = sv_ident(&m.signal(ff.signal).name);
        if let Some(arst) = &ff.async_reset {
            let arst_edge = match &m.expr(arst.cond).kind {
                ExprKind::Signal(s) => format!(" or posedge {}", sv_ident(&m.signal(*s).name)),
                ExprKind::Not(inner) => match &m.expr(*inner).kind {
                    ExprKind::Signal(s) => format!(" or negedge {}", sv_ident(&m.signal(*s).name)),
                    _ => String::new(),
                },
                _ => String::new(),
            };
            let _ = writeln!(out, "    always_ff @({clk_edge}{arst_edge}) begin");
            let _ = writeln!(out, "        if ({}) begin", fmt_sv_expr(m, arst.cond));
            let _ = writeln!(out, "            {sig} <= {};", fmt_sv_expr(m, arst.reset_val));
            let _ = writeln!(out, "        end else begin");
            let _ = writeln!(out, "            {sig} <= {};", fmt_sv_expr(m, ff.next));
            let _ = writeln!(out, "        end");
            let _ = writeln!(out, "    end");
        } else {
            let _ = writeln!(out, "    always_ff @({clk_edge}) begin");
            let _ = writeln!(out, "        {sig} <= {};", fmt_sv_expr(m, ff.next));
            let _ = writeln!(out, "    end");
        }
    }

    for mw in &m.mem_writes {
        let clk_edge = match mw.clock {
            Some(c) => {
                let edge = match c.edge {
                    crate::ClockEdge::PosEdge => "posedge",
                    crate::ClockEdge::NegEdge => "negedge",
                };
                format!("{edge} {}", sv_ident(&m.signal(c.signal).name))
            }
            None => format!("posedge {default_clk}"),
        };
        let _ = writeln!(out, "    always_ff @({clk_edge}) begin");
        let _ = writeln!(out, "        if ({}) begin", fmt_sv_expr(m, mw.enable));
        let _ = writeln!(
            out,
            "            {}[{}] <= {};",
            sv_ident(&m.memory(mw.mem).name),
            fmt_sv_expr(m, mw.addr),
            fmt_sv_expr(m, mw.data)
        );
        let _ = writeln!(out, "        end");
        let _ = writeln!(out, "    end");
    }

    let _ = writeln!(out, "endmodule");
    out
}
