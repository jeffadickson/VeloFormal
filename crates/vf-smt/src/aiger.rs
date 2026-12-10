use anyhow::{bail, Result};
use std::collections::{HashMap, HashSet};
use vf_ir::{ExprId, ExprKind, MemId, Module, PropertyKind, SignalId, SignalKind};

/// AIGER literal: even = non-inverted (`2*var`), odd = inverted (`2*var + 1`).
/// `0` = constant FALSE, `1` = constant TRUE.
pub type Lit = u32;

pub const FALSE: Lit = 0;
pub const TRUE: Lit = 1;

#[inline]
pub fn neg(l: Lit) -> Lit {
    l ^ 1
}

#[derive(Debug, Clone)]
pub struct AigCircuit {
    pub num_inputs: u32,
    pub latches: Vec<Lit>,
    pub bad_outputs: Vec<(String, Lit)>,
    /// AND gates: index `i` has variable `1 + num_inputs + latches.len() + i`?
    /// Stored internally with arbitrary node ids during construction, then renumbered
    /// into canonical AIGER binary topological order in `to_binary_aig()`.
    nodes: Vec<AigNode>,
    and_table: HashMap<(Lit, Lit), Lit>,
}

#[derive(Debug, Clone, Copy)]
enum AigNode {
    Const,
    Input(u32),
    Latch(u32),
    And(Lit, Lit),
}

impl AigCircuit {
    fn new() -> Self {
        Self {
            num_inputs: 0,
            latches: Vec::new(),
            bad_outputs: Vec::new(),
            nodes: vec![AigNode::Const], // var 0 = FALSE
            and_table: HashMap::new(),
        }
    }

    fn new_input(&mut self) -> Lit {
        let idx = self.num_inputs;
        self.num_inputs += 1;
        let var = self.nodes.len() as u32;
        self.nodes.push(AigNode::Input(idx));
        var << 1
    }

    fn new_latch(&mut self) -> (usize, Lit) {
        let idx = self.latches.len();
        self.latches.push(FALSE);
        let var = self.nodes.len() as u32;
        self.nodes.push(AigNode::Latch(idx as u32));
        (idx, var << 1)
    }

    fn set_latch_next(&mut self, idx: usize, next: Lit) {
        self.latches[idx] = next;
    }

    fn and(&mut self, mut a: Lit, mut b: Lit) -> Lit {
        if a == FALSE || b == FALSE {
            return FALSE;
        }
        if a == TRUE {
            return b;
        }
        if b == TRUE {
            return a;
        }
        if a == b {
            return a;
        }
        if a == neg(b) {
            return FALSE;
        }
        // 2-level Brummayer-Biere AIG structural rewriting rules.
        if (a & 1) == 0 {
            if let AigNode::And(x, y) = self.nodes[(a >> 1) as usize] {
                if b == x || b == y {
                    return a;
                }
                if b == neg(x) || b == neg(y) {
                    return FALSE;
                }
            }
        } else if let AigNode::And(x, y) = self.nodes[(a >> 1) as usize] {
            if b == neg(x) || b == neg(y) {
                return b;
            }
            if b == x {
                return self.and(x, neg(y));
            }
            if b == y {
                return self.and(y, neg(x));
            }
        }
        if (b & 1) == 0 {
            if let AigNode::And(x, y) = self.nodes[(b >> 1) as usize] {
                if a == x || a == y {
                    return b;
                }
                if a == neg(x) || a == neg(y) {
                    return FALSE;
                }
            }
        } else if let AigNode::And(x, y) = self.nodes[(b >> 1) as usize] {
            if a == neg(x) || a == neg(y) {
                return a;
            }
            if a == x {
                return self.and(x, neg(y));
            }
            if a == y {
                return self.and(y, neg(x));
            }
        }

        if a < b {
            std::mem::swap(&mut a, &mut b);
        }
        if let Some(&existing) = self.and_table.get(&(a, b)) {
            return existing;
        }
        let var = self.nodes.len() as u32;
        self.nodes.push(AigNode::And(a, b));
        let lit = var << 1;
        self.and_table.insert((a, b), lit);
        lit
    }

    fn or(&mut self, a: Lit, b: Lit) -> Lit {
        neg(self.and(neg(a), neg(b)))
    }

    fn xor(&mut self, a: Lit, b: Lit) -> Lit {
        let t1 = self.and(a, neg(b));
        let t2 = self.and(neg(a), b);
        self.or(t1, t2)
    }

    fn mux(&mut self, cond: Lit, then_v: Lit, else_v: Lit) -> Lit {
        if cond == TRUE {
            return then_v;
        }
        if cond == FALSE {
            return else_v;
        }
        if then_v == else_v {
            return then_v;
        }
        let t = self.and(cond, then_v);
        let e = self.and(neg(cond), else_v);
        self.or(t, e)
    }

    /// Canonical topologically-ordered AIGER representation suitable for binary export,
    /// native SAT/IC3-PDR, and Certifaiger witness generation.
    pub fn to_canonical_aig(&self) -> CanonicalAig {
        let num_i = self.num_inputs;
        let num_l = self.latches.len() as u32;

        // Map internal node variable -> canonical AIGER variable:
        //   0 -> 0 (FALSE)
        //   Input(k) -> 1 + k
        //   Latch(k) -> 1 + num_i + k
        //   And -> assigned in DFS topological post-order starting at 1 + num_i + num_l
        let mut var_map: Vec<Option<u32>> = vec![None; self.nodes.len()];
        var_map[0] = Some(0);
        for (v, node) in self.nodes.iter().enumerate() {
            match *node {
                AigNode::Const => var_map[v] = Some(0),
                AigNode::Input(k) => var_map[v] = Some(1 + k),
                AigNode::Latch(k) => var_map[v] = Some(1 + num_i + k),
                AigNode::And(_, _) => {}
            }
        }

        let mut next_and_var = 1 + num_i + num_l;
        let mut ordered_ands: Vec<(Lit, Lit)> = Vec::new();
        let mut stack: Vec<(usize, bool)> = Vec::new();

        // Iterative post-order DFS avoids stack overflow on deep multiplier/divider AIG chains.
        let mut map_lit = |lit: Lit,
                           var_map: &mut [Option<u32>],
                           next_and_var: &mut u32,
                           ordered_ands: &mut Vec<(Lit, Lit)>|
         -> Lit {
            let root_v = (lit >> 1) as usize;
            let root_inv = lit & 1;
            if let Some(mv) = var_map[root_v] {
                return (mv << 1) | root_inv;
            }
            stack.clear();
            stack.push((root_v, false));
            while let Some((v, expanded)) = stack.pop() {
                if var_map[v].is_some() {
                    continue;
                }
                let AigNode::And(a, b) = self.nodes[v] else {
                    continue;
                };
                if !expanded {
                    stack.push((v, true));
                    let vb = (b >> 1) as usize;
                    if var_map[vb].is_none() {
                        stack.push((vb, false));
                    }
                    let va = (a >> 1) as usize;
                    if var_map[va].is_none() {
                        stack.push((va, false));
                    }
                } else {
                    let ma = (var_map[(a >> 1) as usize].unwrap() << 1) | (a & 1);
                    let mb = (var_map[(b >> 1) as usize].unwrap() << 1) | (b & 1);
                    let (rhs0, rhs1) = if ma >= mb { (ma, mb) } else { (mb, ma) };
                    let mv = *next_and_var;
                    *next_and_var += 1;
                    var_map[v] = Some(mv);
                    ordered_ands.push((rhs0, rhs1));
                }
            }
            (var_map[root_v].unwrap() << 1) | root_inv
        };

        // Visit all latch next-states and bad outputs to collect reachable AND gates.
        let mut mapped_latches = Vec::with_capacity(self.latches.len());
        for &l in &self.latches {
            mapped_latches.push(map_lit(l, &mut var_map, &mut next_and_var, &mut ordered_ands));
        }
        let mut mapped_outputs = Vec::with_capacity(self.bad_outputs.len());
        let mut output_names = Vec::with_capacity(self.bad_outputs.len());
        for (name, l) in &self.bad_outputs {
            output_names.push(name.clone());
            mapped_outputs.push(map_lit(*l, &mut var_map, &mut next_and_var, &mut ordered_ands));
        }

        CanonicalAig {
            num_inputs: num_i,
            latches: mapped_latches,
            outputs: mapped_outputs,
            output_names,
            ands: ordered_ands,
        }
    }

    /// Encode into standard binary AIGER 1.0 format (`aig M I L O A`) with all latches
    /// zero-initialized and all assumptions folded into the bad outputs.
    pub fn to_binary_aig(&self) -> Vec<u8> {
        self.to_canonical_aig().to_binary_aig()
    }
}

#[derive(Debug, Clone)]
pub struct CanonicalAig {
    pub num_inputs: u32,
    pub latches: Vec<Lit>,
    pub outputs: Vec<Lit>,
    pub output_names: Vec<String>,
    pub ands: Vec<(Lit, Lit)>,
}

impl CanonicalAig {
    pub fn num_latches(&self) -> u32 {
        self.latches.len() as u32
    }

    pub fn first_latch_var(&self) -> u32 {
        1 + self.num_inputs
    }

    pub fn first_and_var(&self) -> u32 {
        1 + self.num_inputs + self.latches.len() as u32
    }

    pub fn max_var(&self) -> u32 {
        self.num_inputs + self.latches.len() as u32 + self.ands.len() as u32
    }

    pub fn to_binary_aig(&self) -> Vec<u8> {
        let num_i = self.num_inputs;
        let num_l = self.latches.len() as u32;
        let num_a = self.ands.len() as u32;
        let max_var = num_i + num_l + num_a;
        let num_o = self.outputs.len() as u32;

        let mut bytes = Vec::new();
        bytes.extend_from_slice(
            format!("aig {max_var} {num_i} {num_l} {num_o} {num_a}\n").as_bytes(),
        );
        for &nl in &self.latches {
            bytes.extend_from_slice(format!("{nl}\n").as_bytes());
        }
        for &ol in &self.outputs {
            bytes.extend_from_slice(format!("{ol}\n").as_bytes());
        }
        for (i, &(rhs0, rhs1)) in self.ands.iter().enumerate() {
            let lhs = (1 + num_i + num_l + i as u32) << 1;
            debug_assert!(lhs > rhs0 && rhs0 >= rhs1);
            encode_uleb128(lhs - rhs0, &mut bytes);
            encode_uleb128(rhs0 - rhs1, &mut bytes);
        }
        for (i, name) in self.output_names.iter().enumerate() {
            let clean: String = name
                .chars()
                .map(|c| if c == '\n' || c == '\r' { '_' } else { c })
                .collect();
            bytes.extend_from_slice(format!("o{i} {clean}\n").as_bytes());
        }
        bytes
    }

    /// Encode into standard AIGER 1.9 binary format (`aig M I L 0 A B`) with explicit bad-property
    /// section `B` and `b{i}` symbol table (compatible with `rIC3`, `suprove`, `avy`, `aigsim`, Certifaiger).
    pub fn to_binary_aig19(&self) -> Vec<u8> {
        let num_i = self.num_inputs;
        let num_l = self.latches.len() as u32;
        let num_a = self.ands.len() as u32;
        let max_var = num_i + num_l + num_a;
        let num_b = self.outputs.len() as u32;

        let mut bytes = Vec::new();
        bytes.extend_from_slice(
            format!("aig {max_var} {num_i} {num_l} 0 {num_a} {num_b}\n").as_bytes(),
        );
        for &nl in &self.latches {
            bytes.extend_from_slice(format!("{nl}\n").as_bytes());
        }
        for &bl in &self.outputs {
            bytes.extend_from_slice(format!("{bl}\n").as_bytes());
        }
        for (i, &(rhs0, rhs1)) in self.ands.iter().enumerate() {
            let lhs = (1 + num_i + num_l + i as u32) << 1;
            debug_assert!(lhs > rhs0 && rhs0 >= rhs1);
            encode_uleb128(lhs - rhs0, &mut bytes);
            encode_uleb128(rhs0 - rhs1, &mut bytes);
        }
        for (i, name) in self.output_names.iter().enumerate() {
            let clean: String = name
                .chars()
                .map(|c| if c == '\n' || c == '\r' { '_' } else { c })
                .collect();
            bytes.extend_from_slice(format!("b{i} {clean}\n").as_bytes());
        }
        bytes
    }

    pub fn from_binary_aig(bytes: &[u8]) -> Result<Self> {
        let mut pos = 0usize;
        let next_line = |pos: &mut usize| -> Result<String> {
            let start = *pos;
            while *pos < bytes.len() && bytes[*pos] != b'\n' {
                *pos += 1;
            }
            if *pos >= bytes.len() {
                bail!("unexpected EOF reading AIGER header");
            }
            let s = std::str::from_utf8(&bytes[start..*pos])?.trim().to_string();
            *pos += 1;
            Ok(s)
        };
        let header = next_line(&mut pos)?;
        let parts: Vec<&str> = header.split_whitespace().collect();
        if parts.len() < 6 || parts[0] != "aig" {
            bail!("invalid binary AIGER header: '{header}'");
        }
        let max_var: u32 = parts[1].parse()?;
        let num_i: u32 = parts[2].parse()?;
        let num_l: u32 = parts[3].parse()?;
        let num_o: u32 = parts[4].parse()?;
        let num_a: u32 = parts[5].parse()?;
        let expected_m = num_i
            .checked_add(num_l)
            .and_then(|x| x.checked_add(num_a))
            .ok_or_else(|| anyhow::anyhow!("AIGER variable count overflow"))?;
        if max_var < expected_m {
            bail!("invalid AIGER header: M={max_var} < I+L+A={expected_m}");
        }
        let max_lit = (max_var << 1) | 1;

        let mut latches = Vec::with_capacity(num_l as usize);
        for _ in 0..num_l {
            let line = next_line(&mut pos)?;
            // Support AIGER 1.9 optional reset literal (`<next> <reset>`).
            let next_tok = line
                .split_whitespace()
                .next()
                .ok_or_else(|| anyhow::anyhow!("empty AIGER latch line"))?;
            let nl = next_tok.parse::<Lit>()?;
            if nl > max_lit {
                bail!("AIGER latch literal {nl} exceeds max literal {max_lit}");
            }
            latches.push(nl);
        }
        let mut outputs = Vec::with_capacity(num_o as usize);
        let mut output_names = Vec::with_capacity(num_o as usize);
        for i in 0..num_o {
            let ol = next_line(&mut pos)?.parse::<Lit>()?;
            if ol > max_lit {
                bail!("AIGER output literal {ol} exceeds max literal {max_lit}");
            }
            outputs.push(ol);
            output_names.push(format!("o{i}"));
        }
        // Skip optional AIGER 1.9 bad/constraint/justice/fairness header sections if present.
        let num_b: u32 = parts.get(6).and_then(|s| s.parse().ok()).unwrap_or(0);
        let num_c: u32 = parts.get(7).and_then(|s| s.parse().ok()).unwrap_or(0);
        let num_j: u32 = parts.get(8).and_then(|s| s.parse().ok()).unwrap_or(0);
        let num_f: u32 = parts.get(9).and_then(|s| s.parse().ok()).unwrap_or(0);
        for i in 0..num_b {
            let bl = next_line(&mut pos)?.parse::<Lit>()?;
            if num_o == 0 {
                outputs.push(bl);
                output_names.push(format!("b{i}"));
            }
        }
        for _ in 0..num_c {
            let _ = next_line(&mut pos)?;
        }
        let mut j_sizes = Vec::with_capacity(num_j as usize);
        for _ in 0..num_j {
            j_sizes.push(next_line(&mut pos)?.parse::<usize>()?);
        }
        for sz in j_sizes {
            for _ in 0..sz {
                let _ = next_line(&mut pos)?;
            }
        }
        for _ in 0..num_f {
            let _ = next_line(&mut pos)?;
        }

        let decode_uleb128 = |pos: &mut usize| -> Result<u32> {
            let mut val = 0u32;
            let mut shift = 0u32;
            loop {
                if *pos >= bytes.len() {
                    bail!("unexpected EOF decoding AIGER AND gate");
                }
                if shift >= 32 {
                    bail!("corrupt AIGER ULEB128 delta (shift overflow)");
                }
                let b = bytes[*pos];
                *pos += 1;
                let low = u32::from(b & 0x7f);
                if shift == 28 && low > 0x0f {
                    bail!("corrupt AIGER ULEB128 delta (u32 overflow)");
                }
                val |= low << shift;
                if (b & 0x80) == 0 {
                    return Ok(val);
                }
                shift += 7;
            }
        };

        let mut ands = Vec::with_capacity(num_a as usize);
        for i in 0..num_a {
            let lhs = (1 + num_i + num_l + i) << 1;
            let d0 = decode_uleb128(&mut pos)?;
            let d1 = decode_uleb128(&mut pos)?;
            let rhs0 = lhs
                .checked_sub(d0)
                .ok_or_else(|| anyhow::anyhow!("corrupt AIGER delta0"))?;
            let rhs1 = rhs0
                .checked_sub(d1)
                .ok_or_else(|| anyhow::anyhow!("corrupt AIGER delta1"))?;
            if rhs0 >= lhs || rhs1 > rhs0 {
                bail!("invalid AIGER AND gate ordering at index {i}");
            }
            ands.push((rhs0, rhs1));
        }

        // Parse optional AIGER symbol table (until `c\n` comment marker or EOF).
        while pos < bytes.len() {
            let start = pos;
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            let line = std::str::from_utf8(&bytes[start..pos]).unwrap_or("").trim();
            if pos < bytes.len() {
                pos += 1;
            }
            if line == "c" {
                break;
            }
            if let Some(rest) = line.strip_prefix('o') {
                if let Some((idx_s, name)) = rest.split_once(' ') {
                    if let Ok(idx) = idx_s.parse::<usize>() {
                        if idx < output_names.len() && !name.is_empty() {
                            output_names[idx] = name.to_string();
                        }
                    }
                }
            }
        }

        Ok(Self {
            num_inputs: num_i,
            latches,
            outputs,
            output_names,
            ands,
        })
    }
}

fn encode_uleb128(mut x: u32, out: &mut Vec<u8>) {
    while x >= 0x80 {
        out.push(((x & 0x7f) as u8) | 0x80);
        x >>= 7;
    }
    out.push(x as u8);
}

/// Parsed AIGER 1.9 witness summary (status `1`, failing bad-property indices `b<n>`,
/// initial latch bit-string, and per-cycle primary input vectors).
#[derive(Debug, Clone)]
pub struct AigerWitness {
    pub bad_indices: Vec<usize>,
    pub init_latches: String,
    pub input_frames: Vec<String>,
}

/// Parse a standard AIGER 1.9 witness stream (`1\nb0\n<init>\n<in0>\n...\n.\n`).
pub fn parse_aiger_witness(text: &str) -> Option<AigerWitness> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    // Find status line `1` (SAT / counterexample).
    let mut found_sat = false;
    for l in lines.by_ref() {
        if l == "1" {
            found_sat = true;
            break;
        }
    }
    if !found_sat {
        return None;
    }
    let prop_line = lines.next()?;
    let mut bad_indices = Vec::new();
    for tok in prop_line.split_whitespace() {
        if let Some(rest) = tok.strip_prefix('b') {
            if let Ok(idx) = rest.parse::<usize>() {
                bad_indices.push(idx);
            }
        }
    }
    let init_latches = lines.next().unwrap_or("").to_string();
    let mut input_frames = Vec::new();
    for l in lines {
        if l == "." {
            break;
        }
        if l.bytes().all(|b| matches!(b, b'0' | b'1' | b'x' | b'X')) {
            input_frames.push(l.to_string());
        }
    }
    Some(AigerWitness {
        bad_indices,
        init_latches,
        input_frames,
    })
}

/// Bit-blast a word-level `vf_ir::Module` into a zero-initialized, constraint-folded AIGER circuit.
pub fn bitblast_to_aig(m: &Module) -> Result<AigCircuit> {
    let mut bb = BitBlaster::new(m);
    bb.build()?;
    Ok(bb.aig)
}

struct BitBlaster<'a> {
    m: &'a Module,
    aig: AigCircuit,
    init_done_lit: Option<Lit>,
    comb_map: HashMap<SignalId, ExprId>,
    visiting_sigs: HashSet<SignalId>,
    sig_bits: HashMap<SignalId, Vec<Lit>>,
    /// (latch_idx, invert_on_write) for each bit of each FF.
    ff_latches: HashMap<SignalId, Vec<(usize, bool)>>,
    /// Bit-blasted memory cells: `mem_id -> [word_0_bits, word_1_bits, ...]`.
    mem_bits: HashMap<MemId, Vec<Vec<Lit>>>,
    mem_latches: HashMap<MemId, Vec<Vec<(usize, bool)>>>,
    expr_cache: HashMap<ExprId, Vec<Lit>>,
}

impl<'a> BitBlaster<'a> {
    fn new(m: &'a Module) -> Self {
        let comb_map: HashMap<SignalId, ExprId> =
            m.comb.iter().map(|c| (c.signal, c.value)).collect();
        Self {
            m,
            aig: AigCircuit::new(),
            init_done_lit: None,
            comb_map,
            visiting_sigs: HashSet::new(),
            sig_bits: HashMap::new(),
            ff_latches: HashMap::new(),
            mem_bits: HashMap::new(),
            mem_latches: HashMap::new(),
            expr_cache: HashMap::new(),
        }
    }

    fn init_done_lit(&mut self) -> Lit {
        if let Some(lit) = self.init_done_lit {
            return lit;
        }
        let (idx, lit) = self.aig.new_latch();
        self.aig.set_latch_next(idx, TRUE);
        self.init_done_lit = Some(lit);
        lit
    }

    fn build(&mut self) -> Result<()> {
        let comb_map: HashMap<SignalId, ExprId> =
            self.m.comb.iter().map(|c| (c.signal, c.value)).collect();
        let ff_map: HashMap<SignalId, &vf_ir::Ff> =
            self.m.ffs.iter().map(|f| (f.signal, f)).collect();
        let comb_sigs: HashSet<SignalId> = self.m.comb.iter().map(|c| c.signal).collect();

        // Collect backward COI over `Assume` and `Assert` properties so dead FFs/memories
        // (including unused memories > 256 words or already-pruned logic) are skipped cleanly.
        let mut needed_sigs: HashSet<SignalId> = HashSet::new();
        let mut needed_mems: HashSet<MemId> = HashSet::new();
        let mut work_exprs: Vec<ExprId> = Vec::new();
        let mut visited_exprs: HashSet<ExprId> = HashSet::new();
        for p in &self.m.properties {
            if matches!(p.kind, PropertyKind::Assume | PropertyKind::Assert) {
                work_exprs.push(p.en);
                work_exprs.push(p.cond);
            }
        }
        while let Some(e) = work_exprs.pop() {
            if !visited_exprs.insert(e) {
                continue;
            }
            match &self.m.expr(e).kind {
                ExprKind::Const(_) => {}
                ExprKind::Signal(s) => {
                    if needed_sigs.insert(*s) {
                        if let Some(&val) = comb_map.get(s) {
                            work_exprs.push(val);
                        }
                        if let Some(ff) = ff_map.get(s) {
                            work_exprs.push(ff.next);
                            if let Some(ar) = &ff.async_reset {
                                work_exprs.push(ar.cond);
                                work_exprs.push(ar.reset_val);
                            }
                        }
                    }
                }
                ExprKind::MemRead { mem, addr } => {
                    work_exprs.push(*addr);
                    if needed_mems.insert(*mem) {
                        for mw in self
                            .m
                            .mem_writes
                            .iter()
                            .chain(self.m.comb_mem_writes.iter())
                            .filter(|w| w.mem == *mem)
                        {
                            work_exprs.push(mw.addr);
                            work_exprs.push(mw.data);
                            work_exprs.push(mw.enable);
                        }
                    }
                }
                ExprKind::Not(a)
                | ExprKind::Neg(a)
                | ExprKind::RedAnd(a)
                | ExprKind::RedOr(a)
                | ExprKind::RedXor(a)
                | ExprKind::Slice { expr: a, .. }
                | ExprKind::Zext { expr: a, .. }
                | ExprKind::Sext { expr: a, .. } => work_exprs.push(*a),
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
                    work_exprs.push(*a);
                    work_exprs.push(*b);
                }
                ExprKind::Mux {
                    cond,
                    then_val,
                    else_val,
                } => {
                    work_exprs.push(*cond);
                    work_exprs.push(*then_val);
                    work_exprs.push(*else_val);
                }
                ExprKind::Concat(parts) => work_exprs.extend(parts.iter().copied()),
            }
        }

        // 1. Allocate primary inputs and state latches (LSB-first vectors of `Lit`).
        for s in &self.m.signals {
            if !needed_sigs.contains(&s.id) {
                continue;
            }
            if let Some(ff) = ff_map.get(&s.id) {
                let mut eff_bits = Vec::with_capacity(s.width as usize);
                let mut latches = Vec::with_capacity(s.width as usize);
                for bit in 0..s.width {
                    let (lidx, llit) = self.aig.new_latch();
                    if let Some(init) = &ff.init {
                        // MSB-first string -> bit `bit` from LSB (safe if init.width < s.width)
                        let inv = if bit < init.width {
                            init.bits.as_bytes()[(init.width - 1 - bit) as usize] == b'1'
                        } else {
                            false
                        };
                        eff_bits.push(if inv { neg(llit) } else { llit });
                        latches.push((lidx, inv));
                    } else {
                        // Unconstrained initial state: choose via PI at cycle 0, latch thereafter.
                        let init_done = self.init_done_lit();
                        let init_pi = self.aig.new_input();
                        let eff = self.aig.mux(init_done, llit, init_pi);
                        eff_bits.push(eff);
                        latches.push((lidx, false));
                    }
                }
                self.sig_bits.insert(s.id, eff_bits);
                self.ff_latches.insert(s.id, latches);
            } else if s.kind == SignalKind::AnyConst {
                let mut eff_bits = Vec::with_capacity(s.width as usize);
                let init_done = self.init_done_lit();
                for _ in 0..s.width {
                    let pi = self.aig.new_input();
                    let (lidx, llit) = self.aig.new_latch();
                    let eff = self.aig.mux(init_done, llit, pi);
                    self.aig.set_latch_next(lidx, eff);
                    eff_bits.push(eff);
                }
                self.sig_bits.insert(s.id, eff_bits);
            } else if !comb_sigs.contains(&s.id) {
                let bits = (0..s.width).map(|_| self.aig.new_input()).collect();
                self.sig_bits.insert(s.id, bits);
            }
        }

        // 2. Bit-blast bounded memories (up to depth 256) into latch arrays (or free PIs for pure
        //    combinational-write memories without sequential writes).
        let mut comb_mem_ids: HashSet<MemId> = HashSet::new();
        for mem in &self.m.memories {
            if !needed_mems.contains(&mem.id) {
                continue;
            }
            if mem.depth > 256 {
                bail!(
                    "memory '{}' has depth {} > 256 (too large for AIGER bit-blasting; use smtbmc)",
                    mem.name,
                    mem.depth
                );
            }
            let has_cw = self.m.comb_mem_writes.iter().any(|w| w.mem == mem.id);
            let has_sw = self.m.mem_writes.iter().any(|w| w.mem == mem.id);
            if has_cw {
                comb_mem_ids.insert(mem.id);
            }
            let init_map: HashMap<u32, &vf_ir::ConstBits> =
                mem.init.iter().map(|(a, v)| (*a, v)).collect();
            let mut words = Vec::with_capacity(mem.depth as usize);
            let mut word_latches = Vec::with_capacity(mem.depth as usize);
            for addr in 0..mem.depth {
                let mut wbits = Vec::with_capacity(mem.data_width as usize);
                let mut wlatches = Vec::with_capacity(mem.data_width as usize);
                for bit in 0..mem.data_width {
                    if has_cw && !has_sw {
                        // Pure combinational memory base: init at cycle 0 if specified, else PI.
                        let pi = self.aig.new_input();
                        if let Some(init) = init_map.get(&addr) {
                            let init_done = self.init_done_lit();
                            let iv = if bit < init.width
                                && init.bits.as_bytes()[(init.width - 1 - bit) as usize] == b'1'
                            {
                                TRUE
                            } else {
                                FALSE
                            };
                            wbits.push(self.aig.mux(init_done, pi, iv));
                        } else {
                            wbits.push(pi);
                        }
                    } else {
                        let (lidx, llit) = self.aig.new_latch();
                        if let Some(init) = init_map.get(&addr) {
                            let inv = if bit < init.width {
                                init.bits.as_bytes()[(init.width - 1 - bit) as usize] == b'1'
                            } else {
                                false
                            };
                            wbits.push(if inv { neg(llit) } else { llit });
                            wlatches.push((lidx, inv));
                        } else {
                            let init_done = self.init_done_lit();
                            let init_pi = self.aig.new_input();
                            let eff = self.aig.mux(init_done, llit, init_pi);
                            wbits.push(eff);
                            wlatches.push((lidx, false));
                        }
                    }
                }
                words.push(wbits);
                if !(has_cw && !has_sw) {
                    word_latches.push(wlatches);
                }
            }
            self.mem_bits.insert(mem.id, words);
            if !(has_cw && !has_sw) {
                self.mem_latches.insert(mem.id, word_latches);
            }
        }

        // 2b. Apply combinational memory writes on top of base memory words before evaluating reads.
        for mem in &self.m.memories {
            if !needed_mems.contains(&mem.id) || !comb_mem_ids.contains(&mem.id) {
                continue;
            }
            let mut cur_words = self.mem_bits[&mem.id].clone();
            let cwrites: Vec<vf_ir::MemWrite> = self
                .m
                .comb_mem_writes
                .iter()
                .filter(|w| w.mem == mem.id)
                .cloned()
                .collect();
            for mw in cwrites {
                let addr_bits = self.blast_expr(mw.addr)?;
                let data_bits = self.blast_expr(mw.data)?;
                let en = self.blast_expr(mw.enable)?[0];
                for addr in 0..mem.depth {
                    let addr_c = self.const_bits_u64(mem.addr_width, addr as u64);
                    let eq = self.blast_eq(&addr_bits, &addr_c);
                    let wr_en = self.aig.and(en, eq);
                    for bit in 0..mem.data_width as usize {
                        let dbit = *data_bits.get(bit).unwrap_or(&FALSE);
                        cur_words[addr as usize][bit] =
                            self.aig.mux(wr_en, dbit, cur_words[addr as usize][bit]);
                    }
                }
            }
            self.mem_bits.insert(mem.id, cur_words);
        }

        // 3. Bit-blast combinational assigns (resolving dependencies on demand so unsorted comb is safe).
        for ca in &self.m.comb {
            if !needed_sigs.contains(&ca.signal) || ff_map.contains_key(&ca.signal) {
                continue;
            }
            let _ = self.resolve_signal(ca.signal)?;
        }

        // 4. Connect flip-flop next-state logic.
        for ff in &self.m.ffs {
            if !needed_sigs.contains(&ff.signal) {
                continue;
            }
            let next_bits = self.blast_expr(ff.next)?;
            let latches = self.ff_latches[&ff.signal].clone();
            for ((lidx, inv), bit_idx) in latches.into_iter().zip(0usize..) {
                let nlit = *next_bits.get(bit_idx).unwrap_or(&FALSE);
                self.aig
                    .set_latch_next(lidx, if inv { neg(nlit) } else { nlit });
            }
        }

        // 5. Connect bit-blasted sequential memory write ports.
        for mem in &self.m.memories {
            if !needed_mems.contains(&mem.id) {
                continue;
            }
            let Some(word_latches) = self.mem_latches.get(&mem.id).cloned() else {
                continue;
            };
            let mut cur_words = self.mem_bits[&mem.id].clone();
            let swrites: Vec<vf_ir::MemWrite> = self
                .m
                .mem_writes
                .iter()
                .filter(|w| w.mem == mem.id)
                .cloned()
                .collect();
            for mw in swrites {
                let addr_bits = self.blast_expr(mw.addr)?;
                let data_bits = self.blast_expr(mw.data)?;
                let en = self.blast_expr(mw.enable)?[0];
                for addr in 0..mem.depth {
                    let addr_c = self.const_bits_u64(mem.addr_width, addr as u64);
                    let eq = self.blast_eq(&addr_bits, &addr_c);
                    let wr_en = self.aig.and(en, eq);
                    for bit in 0..mem.data_width as usize {
                        let dbit = *data_bits.get(bit).unwrap_or(&FALSE);
                        cur_words[addr as usize][bit] =
                            self.aig.mux(wr_en, dbit, cur_words[addr as usize][bit]);
                    }
                }
            }
            for (addr, latches) in word_latches.into_iter().enumerate() {
                for (bit, (lidx, inv)) in latches.into_iter().enumerate() {
                    let nlit = cur_words[addr][bit];
                    self.aig
                        .set_latch_next(lidx, if inv { neg(nlit) } else { nlit });
                }
            }
        }

        // 6. Fold all assumptions into a sticky `$assumes_violated` latch (`init = 0`), allocated
        //    lazily only when at least one `Assume` exists (so combinational modules keep 0 latches).
        let mut has_assumes = false;
        let mut assumes_now = TRUE;
        for p in &self.m.properties {
            if p.kind == PropertyKind::Assume {
                has_assumes = true;
                let en = self.blast_expr(p.en)?[0];
                let cond = self.blast_expr(p.cond)?[0];
                // en => cond  ===  !en | cond
                let ok = self.aig.or(neg(en), cond);
                assumes_now = self.aig.and(assumes_now, ok);
            }
        }

        let assumes_valid = if has_assumes && assumes_now != TRUE {
            let (viol_idx, viol_q) = self.aig.new_latch();
            let viol_now = self.aig.or(viol_q, neg(assumes_now));
            self.aig.set_latch_next(viol_idx, viol_now);
            neg(viol_now)
        } else {
            TRUE
        };

        // 7. Emit folded bad outputs for every Assert property.
        for p in &self.m.properties {
            if p.kind == PropertyKind::Assert {
                let en = self.blast_expr(p.en)?[0];
                let cond = self.blast_expr(p.cond)?[0];
                let raw_fail = self.aig.and(en, neg(cond));
                let bad = self.aig.and(assumes_valid, raw_fail);
                self.aig.bad_outputs.push((p.name.clone(), bad));
            }
        }

        Ok(())
    }

    fn const_bits_u64(&self, width: u32, val: u64) -> Vec<Lit> {
        (0..width)
            .map(|i| if i < 64 && ((val >> i) & 1) != 0 { TRUE } else { FALSE })
            .collect()
    }

    fn resolve_signal(&mut self, s: SignalId) -> Result<Vec<Lit>> {
        if let Some(bits) = self.sig_bits.get(&s) {
            return Ok(bits.clone());
        }
        if !self.visiting_sigs.contains(&s) {
            if let Some(&rhs) = self.comb_map.get(&s) {
                self.visiting_sigs.insert(s);
                let bits = self.blast_expr(rhs)?;
                self.visiting_sigs.remove(&s);
                self.sig_bits.insert(s, bits.clone());
                return Ok(bits);
            }
        }
        let w = self.m.signal(s).width;
        let bits: Vec<Lit> = (0..w).map(|_| self.aig.new_input()).collect();
        self.sig_bits.insert(s, bits.clone());
        Ok(bits)
    }

    fn blast_expr(&mut self, id: ExprId) -> Result<Vec<Lit>> {
        if let Some(v) = self.expr_cache.get(&id) {
            return Ok(v.clone());
        }
        let node = self.m.expr(id).clone();
        let bits = match node.kind {
            ExprKind::Const(c) => (0..c.width)
                .map(|i| {
                    if c.bits.as_bytes()[(c.width - 1 - i) as usize] == b'1' {
                        TRUE
                    } else {
                        FALSE
                    }
                })
                .collect(),
            ExprKind::Signal(s) => self.resolve_signal(s)?,
            ExprKind::Not(a) => self.blast_expr(a)?.into_iter().map(neg).collect(),
            ExprKind::Neg(a) => {
                let inv: Vec<Lit> = self.blast_expr(a)?.into_iter().map(neg).collect();
                let one = self.const_bits_u64(inv.len() as u32, 1);
                self.blast_add(&inv, &one)
            }
            ExprKind::RedAnd(a) => {
                let bits = self.blast_expr(a)?;
                vec![self.blast_reduce_tree(bits, TRUE, |aig, x, y| aig.and(x, y))]
            }
            ExprKind::RedOr(a) => {
                let bits = self.blast_expr(a)?;
                vec![self.blast_reduce_tree(bits, FALSE, |aig, x, y| aig.or(x, y))]
            }
            ExprKind::RedXor(a) => {
                let bits = self.blast_expr(a)?;
                vec![self.blast_reduce_tree(bits, FALSE, |aig, x, y| aig.xor(x, y))]
            }
            ExprKind::Add(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                self.blast_add(&a, &b)
            }
            ExprKind::Sub(a, b) => {
                let a = self.blast_expr(a)?;
                let b_inv: Vec<Lit> = self.blast_expr(b)?.into_iter().map(neg).collect();
                self.blast_add_cin(&a, &b_inv, TRUE)
            }
            ExprKind::Mul(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                let w = a.len();
                let mut acc = vec![FALSE; w];
                for (i, &bi) in b.iter().take(w).enumerate() {
                    if bi == FALSE {
                        continue;
                    }
                    let mut pp = vec![FALSE; w];
                    for j in 0..(w - i) {
                        pp[i + j] = self.aig.and(a[j], bi);
                    }
                    acc = self.blast_add(&acc, &pp);
                }
                acc
            }
            ExprKind::UDiv(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                self.blast_udiv_rem(&a, &b).0
            }
            ExprKind::UMod(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                self.blast_udiv_rem(&a, &b).1
            }
            ExprKind::SDiv(a, b) | ExprKind::SMod(a, b) => {
                let is_div = matches!(node.kind, ExprKind::SDiv(_, _));
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                let sa = *a.last().unwrap();
                let sb = *b.last().unwrap();
                let abs_a = self.blast_abs(&a, sa);
                let abs_b = self.blast_abs(&b, sb);
                let (q_u, r_u) = self.blast_udiv_rem(&abs_a, &abs_b);
                if is_div {
                    let q_sign = self.aig.xor(sa, sb);
                    self.blast_cond_neg(&q_u, q_sign)
                } else {
                    self.blast_cond_neg(&r_u, sa)
                }
            }
            ExprKind::And(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                a.into_iter().zip(b).map(|(x, y)| self.aig.and(x, y)).collect()
            }
            ExprKind::Or(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                a.into_iter().zip(b).map(|(x, y)| self.aig.or(x, y)).collect()
            }
            ExprKind::Xor(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                a.into_iter().zip(b).map(|(x, y)| self.aig.xor(x, y)).collect()
            }
            ExprKind::Shl(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                self.blast_shift(&a, &b, true, FALSE)
            }
            ExprKind::Lshr(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                self.blast_shift(&a, &b, false, FALSE)
            }
            ExprKind::Ashr(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                let sign = *a.last().unwrap();
                self.blast_shift(&a, &b, false, sign)
            }
            ExprKind::Eq(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                vec![self.blast_eq(&a, &b)]
            }
            ExprKind::Ne(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                vec![neg(self.blast_eq(&a, &b))]
            }
            ExprKind::Ult(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                vec![self.blast_ult(&a, &b)]
            }
            ExprKind::Ule(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                vec![neg(self.blast_ult(&b, &a))]
            }
            ExprKind::Slt(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                vec![self.blast_slt(&a, &b)]
            }
            ExprKind::Sle(a, b) => {
                let a = self.blast_expr(a)?;
                let b = self.blast_expr(b)?;
                vec![neg(self.blast_slt(&b, &a))]
            }
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => {
                let c = self.blast_expr(cond)?[0];
                let t = self.blast_expr(then_val)?;
                let e = self.blast_expr(else_val)?;
                t.into_iter()
                    .zip(e)
                    .map(|(tv, ev)| self.aig.mux(c, tv, ev))
                    .collect()
            }
            ExprKind::Concat(parts) => {
                // `parts` is MSB-first, internal vectors are LSB-first!
                let mut out = Vec::new();
                for &p in parts.iter().rev() {
                    out.extend(self.blast_expr(p)?);
                }
                out
            }
            ExprKind::Slice { expr, hi, lo } => {
                let base = self.blast_expr(expr)?;
                base[lo as usize..=hi as usize].to_vec()
            }
            ExprKind::Zext { expr, width } => {
                let mut v = self.blast_expr(expr)?;
                v.resize(width as usize, FALSE);
                v
            }
            ExprKind::Sext { expr, width } => {
                let mut v = self.blast_expr(expr)?;
                let sign = *v.last().unwrap_or(&FALSE);
                v.resize(width as usize, sign);
                v
            }
            ExprKind::MemRead { mem, addr } => {
                let addr_bits = self.blast_expr(addr)?;
                let words = self.mem_bits[&mem].clone();
                let dw = self.m.memory(mem).data_width as usize;
                let aw = self.m.memory(mem).addr_width;
                let mut acc = vec![FALSE; dw];
                for (idx, word) in words.iter().enumerate() {
                    let c = self.const_bits_u64(aw, idx as u64);
                    let eq = self.blast_eq(&addr_bits, &c);
                    for bit in 0..dw {
                        acc[bit] = self.aig.mux(eq, word[bit], acc[bit]);
                    }
                }
                acc
            }
        };
        self.expr_cache.insert(id, bits.clone());
        Ok(bits)
    }

    fn blast_reduce_tree<F>(&mut self, mut bits: Vec<Lit>, identity: Lit, mut op: F) -> Lit
    where
        F: FnMut(&mut AigCircuit, Lit, Lit) -> Lit,
    {
        if bits.is_empty() {
            return identity;
        }
        while bits.len() > 1 {
            let mut next = Vec::with_capacity(bits.len().div_ceil(2));
            let mut it = bits.into_iter();
            while let Some(x) = it.next() {
                if let Some(y) = it.next() {
                    next.push(op(&mut self.aig, x, y));
                } else {
                    next.push(x);
                }
            }
            bits = next;
        }
        bits[0]
    }

    fn blast_add(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        self.blast_add_cin(a, b, FALSE)
    }

    fn blast_add_cin(&mut self, a: &[Lit], b: &[Lit], carry: Lit) -> Vec<Lit> {
        self.blast_add_cin_cout(a, b, carry).0
    }

    fn blast_add_cin_cout(&mut self, a: &[Lit], b: &[Lit], mut carry: Lit) -> (Vec<Lit>, Lit) {
        let mut out = Vec::with_capacity(a.len());
        for (&ai, &bi) in a.iter().zip(b.iter()) {
            let axb = self.aig.xor(ai, bi);
            let sum = self.aig.xor(axb, carry);
            let c1 = self.aig.and(ai, bi);
            let c2 = self.aig.and(axb, carry);
            carry = self.aig.or(c1, c2);
            out.push(sum);
        }
        (out, carry)
    }

    fn blast_eq(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
        let eqs: Vec<Lit> = a
            .iter()
            .zip(b.iter())
            .map(|(&ai, &bi)| neg(self.aig.xor(ai, bi)))
            .collect();
        self.blast_reduce_tree(eqs, TRUE, |aig, x, y| aig.and(x, y))
    }

    fn blast_ult(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
        // Unsigned a < b: borrow recurrence lt' = (~a & b) | ((~a | b) & lt) (3 ANDs/bit).
        let mut lt = FALSE;
        for (&ai, &bi) in a.iter().zip(b.iter()) {
            let na_and_b = self.aig.and(neg(ai), bi);
            let na_or_b = self.aig.or(neg(ai), bi);
            let keep = self.aig.and(na_or_b, lt);
            lt = self.aig.or(na_and_b, keep);
        }
        lt
    }

    fn blast_slt(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
        // Flip MSB of both operands and do unsigned `<`!
        let mut af = a.to_vec();
        let mut bf = b.to_vec();
        if let Some(last) = af.last_mut() {
            *last = neg(*last);
        }
        if let Some(last) = bf.last_mut() {
            *last = neg(*last);
        }
        self.blast_ult(&af, &bf)
    }

    fn blast_shift(&mut self, a: &[Lit], sh: &[Lit], left: bool, fill: Lit) -> Vec<Lit> {
        let w = a.len();
        let mut cur = a.to_vec();
        let stages = (w.next_power_of_two().trailing_zeros() as usize).max(1);
        for s in 0..stages.min(sh.len()) {
            let step = 1usize << s;
            let bit = sh[s];
            let mut next = Vec::with_capacity(w);
            for i in 0..w {
                let shifted = if left {
                    if i >= step { cur[i - step] } else { fill }
                } else if i + step < w {
                    cur[i + step]
                } else {
                    fill
                };
                next.push(self.aig.mux(bit, shifted, cur[i]));
            }
            cur = next;
        }
        // If shift amount >= w (any upper bit of `sh` is 1), fill all bits.
        if sh.len() > stages {
            let mut overflow = FALSE;
            for &b in &sh[stages..] {
                overflow = self.aig.or(overflow, b);
            }
            for x in &mut cur {
                *x = self.aig.mux(overflow, fill, *x);
            }
        }
        cur
    }

    fn blast_cond_neg(&mut self, a: &[Lit], do_neg: Lit) -> Vec<Lit> {
        let inv: Vec<Lit> = a.iter().map(|&l| neg(l)).collect();
        let one = self.const_bits_u64(a.len() as u32, 1);
        let negated = self.blast_add(&inv, &one);
        a.iter()
            .zip(negated)
            .map(|(&orig, neg_v)| self.aig.mux(do_neg, neg_v, orig))
            .collect()
    }

    fn blast_abs(&mut self, a: &[Lit], sign: Lit) -> Vec<Lit> {
        self.blast_cond_neg(a, sign)
    }

    fn blast_udiv_rem(&mut self, a: &[Lit], b: &[Lit]) -> (Vec<Lit>, Vec<Lit>) {
        let w = a.len();
        let mut rem = vec![FALSE; w];
        let mut quot = vec![FALSE; w];
        let b_inv: Vec<Lit> = b.iter().map(|&l| neg(l)).collect();
        for i in (0..w).rev() {
            // shift rem left by 1, bring in a[i]
            let mut next_rem = Vec::with_capacity(w);
            next_rem.push(a[i]);
            next_rem.extend_from_slice(&rem[..w - 1]);
            // Compute next_rem - b once: carry-out == 1 iff next_rem >= b (~2x fewer gates).
            let (sub, ge) = self.blast_add_cin_cout(&next_rem, &b_inv, TRUE);
            rem = next_rem
                .into_iter()
                .zip(sub)
                .map(|(nr, s)| self.aig.mux(ge, s, nr))
                .collect();
            quot[i] = ge;
        }
        (quot, rem)
    }
}
