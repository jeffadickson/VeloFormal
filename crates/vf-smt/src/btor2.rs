use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use vf_ir::{ConstBits, ExprId, ExprKind, MemId, Module, PropertyKind, SignalId, SignalKind};

/// Parse a standard BTOR2 witness (`sat`, `b<idx>`, `#<t>` state frames, `@<t>` input frames)
/// directly into `TraceFrame`s (populated with state/input signal values from the witness),
/// avoiding a redundant SMT BMC replay when Pono / btormc emits a complete witness!
pub fn parse_btor2_witness(text: &str, m: &Module) -> Option<Vec<crate::solver::TraceFrame>> {
    let ff_sigs: HashSet<SignalId> = m.ffs.iter().map(|f| f.signal).collect();
    let comb_sigs: HashSet<SignalId> = m.comb.iter().map(|c| c.signal).collect();

    // Reconstruct the exact 0-based BTOR2 state & input ordering emitted by `BtorBuilder::build`:
    let mut state_sigs: Vec<SignalId> = Vec::new();
    let mut input_sigs: Vec<SignalId> = Vec::new();
    for s in &m.signals {
        if ff_sigs.contains(&s.id) || s.kind == SignalKind::AnyConst {
            state_sigs.push(s.id);
        } else if !comb_sigs.contains(&s.id) {
            input_sigs.push(s.id);
        }
    }

    let mut frame_maps: Vec<HashMap<String, ConstBits>> = Vec::new();
    let mut cur_step: Option<usize> = None;
    let mut in_state_section = false;
    let mut saw_frame = false;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line == "." {
            break;
        }
        if let Some(rest) = line.strip_prefix('#') {
            if let Ok(t) = rest.parse::<usize>() {
                cur_step = Some(t);
                in_state_section = true;
                saw_frame = true;
                if frame_maps.len() <= t {
                    frame_maps.resize_with(t + 1, HashMap::new);
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix('@') {
            if let Ok(t) = rest.parse::<usize>() {
                cur_step = Some(t);
                in_state_section = false;
                saw_frame = true;
                if frame_maps.len() <= t {
                    frame_maps.resize_with(t + 1, HashMap::new);
                }
            }
            continue;
        }
        let Some(step) = cur_step else { continue };
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        // Skip array slot lines (`idx [addr] val`) for scalar TraceFrame extraction.
        if parts[1].starts_with('[') {
            continue;
        }
        let Ok(idx) = parts[0].parse::<usize>() else {
            continue;
        };
        let raw_bits = parts[1];
        if !raw_bits
            .bytes()
            .all(|b| matches!(b, b'0' | b'1' | b'x' | b'X'))
        {
            continue;
        }
        let clean_bits: String = raw_bits
            .bytes()
            .map(|b| if b == b'1' { '1' } else { '0' })
            .collect();
        // Optional trailing symbol name in witness (`<idx> <bits> <sym>`) overrides positional index.
        let sig_opt = parts
            .get(2)
            .and_then(|sym| m.find_signal(sym))
            .or_else(|| {
                if in_state_section {
                    state_sigs.get(idx).copied()
                } else {
                    input_sigs.get(idx).copied()
                }
            });
        if let Some(sid) = sig_opt {
            let s = m.signal(sid);
            let cb = ConstBits::new(clean_bits.len() as u32, clean_bits).resize_zext(s.width);
            frame_maps[step].insert(s.name.clone(), cb);
        }
    }

    if !saw_frame || frame_maps.is_empty() {
        return None;
    }

    let mut frames = Vec::with_capacity(frame_maps.len());
    for (step, fmap) in frame_maps.into_iter().enumerate() {
        let mut values = Vec::with_capacity(m.signals.len());
        for s in &m.signals {
            if let Some(v) = fmap.get(&s.name) {
                values.push((s.name.clone(), v.clone()));
            }
        }
        frames.push(crate::solver::TraceFrame { step, values });
    }
    Some(frames)
}

/// Export a `vf_ir::Module` to standard BTOR2 format (compatible with Bitwuzla, Pono, rIC3, AVR).
pub fn export_btor2(m: &Module) -> String {
    let mut b = BtorBuilder::new(m, false);
    b.build()
}

/// Export a `vf_ir::Module` to BTOR2 with all `Assert` properties folded into a single `bad` node.
/// Required for solvers like Pono and AVR that default to checking only `bad` index 0.
pub fn export_btor2_combined_bad(m: &Module) -> String {
    let mut b = BtorBuilder::new(m, true);
    b.build()
}

fn sanitize_btor_sym(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_whitespace() || c == ';' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect()
}

struct BtorBuilder<'a> {
    m: &'a Module,
    combine_bad: bool,
    next_id: usize,
    out: String,
    bv_sorts: HashMap<u32, usize>,
    arr_sorts: HashMap<(u32, u32), usize>,
    const_nodes: HashMap<(u32, String), usize>,
    sig_nodes: HashMap<SignalId, usize>,
    mem_nodes: HashMap<MemId, usize>,
    mem_state_nodes: HashMap<MemId, usize>,
    expr_nodes: HashMap<ExprId, usize>,
    comb_map: HashMap<SignalId, ExprId>,
    visiting_sigs: HashSet<SignalId>,
}

impl<'a> BtorBuilder<'a> {
    fn new(m: &'a Module, combine_bad: bool) -> Self {
        Self {
            m,
            combine_bad,
            next_id: 1,
            out: String::with_capacity(4096),
            bv_sorts: HashMap::new(),
            arr_sorts: HashMap::new(),
            const_nodes: HashMap::new(),
            sig_nodes: HashMap::new(),
            mem_nodes: HashMap::new(),
            mem_state_nodes: HashMap::new(),
            expr_nodes: HashMap::new(),
            comb_map: HashMap::new(),
            visiting_sigs: HashSet::new(),
        }
    }

    fn alloc(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn bv_sort(&mut self, width: u32) -> usize {
        if let Some(&id) = self.bv_sorts.get(&width) {
            return id;
        }
        let id = self.alloc();
        let _ = writeln!(self.out, "{id} sort bitvec {width}");
        self.bv_sorts.insert(width, id);
        id
    }

    fn arr_sort(&mut self, addr_w: u32, data_w: u32) -> usize {
        if let Some(&id) = self.arr_sorts.get(&(addr_w, data_w)) {
            return id;
        }
        let a = self.bv_sort(addr_w);
        let d = self.bv_sort(data_w);
        let id = self.alloc();
        let _ = writeln!(self.out, "{id} sort array {a} {d}");
        self.arr_sorts.insert((addr_w, data_w), id);
        id
    }

    fn emit_const(&mut self, c: &ConstBits) -> usize {
        let key = (c.width, c.bits.clone());
        if let Some(&id) = self.const_nodes.get(&key) {
            return id;
        }
        let sort = self.bv_sort(c.width);
        let id = self.alloc();
        let _ = writeln!(self.out, "{id} const {sort} {}", c.bits);
        self.const_nodes.insert(key, id);
        id
    }

    fn build(&mut self) -> String {
        let _ = writeln!(
            self.out,
            "; BTOR2 exported by VeloFormal for module {}",
            sanitize_btor_sym(&self.m.name)
        );

        let ff_sigs: HashSet<SignalId> = self.m.ffs.iter().map(|f| f.signal).collect();
        let comb_sigs: HashSet<SignalId> = self.m.comb.iter().map(|c| c.signal).collect();
        let has_mem_init = self.m.memories.iter().any(|mem| !mem.init.is_empty());
        let has_live = self
            .m
            .properties
            .iter()
            .any(|p| p.kind == PropertyKind::Live);

        // 0. Pre-emit all init constants before declaring any `state` nodes
        // (btor2parser / pono requires `state_id > init_val_id`).
        let c1_zero = if has_mem_init || has_live {
            Some(self.emit_const(&ConstBits::zero(1)))
        } else {
            None
        };
        let c1_one = if has_mem_init {
            Some(self.emit_const(&ConstBits::from_u64(1, 1)))
        } else {
            None
        };
        for ff in &self.m.ffs {
            if let Some(init) = &ff.init {
                let w = self.m.signal(ff.signal).width;
                let init_w = if init.width == w {
                    init.clone()
                } else {
                    init.resize_zext(w)
                };
                self.emit_const(&init_w);
            }
        }
        for mem in &self.m.memories {
            for (addr, val) in &mem.init {
                let ab = ConstBits::from_u64(mem.addr_width, *addr as u64);
                let vw = if val.width == mem.data_width {
                    val.clone()
                } else {
                    val.resize_zext(mem.data_width)
                };
                self.emit_const(&ab);
                self.emit_const(&vw);
            }
        }

        // Optional cycle-0 init flag for partial `mem.init` constraints (init=1, next=0).
        let init_flag_state = if has_mem_init {
            let s1 = self.bv_sort(1);
            let st = self.alloc();
            let _ = writeln!(self.out, "{st} state {s1} $vf_btor_init");
            let iid = self.alloc();
            let _ = writeln!(self.out, "{iid} init {s1} {st} {}", c1_one.unwrap());
            let nid = self.alloc();
            let _ = writeln!(self.out, "{nid} next {s1} {st} {}", c1_zero.unwrap());
            Some(st)
        } else {
            None
        };

        // 1. Declare inputs and state registers (including AnyConst as self-holding states).
        for s in &self.m.signals {
            let sym = sanitize_btor_sym(&s.name);
            if ff_sigs.contains(&s.id) || s.kind == SignalKind::AnyConst {
                let sort = self.bv_sort(s.width);
                let id = self.alloc();
                let _ = writeln!(self.out, "{id} state {sort} {sym}");
                self.sig_nodes.insert(s.id, id);
                if s.kind == SignalKind::AnyConst && !ff_sigs.contains(&s.id) {
                    let nid = self.alloc();
                    let _ = writeln!(self.out, "{nid} next {sort} {id} {id}");
                }
            } else if !comb_sigs.contains(&s.id) {
                let sort = self.bv_sort(s.width);
                let id = self.alloc();
                let _ = writeln!(self.out, "{id} input {sort} {sym}");
                self.sig_nodes.insert(s.id, id);
            }
        }

        // 2. Declare memory states (and initial constraints if `mem.init` is present).
        for mem in &self.m.memories {
            let sort = self.arr_sort(mem.addr_width, mem.data_width);
            let id = self.alloc();
            let _ = writeln!(self.out, "{id} state {sort} {}", sanitize_btor_sym(&mem.name));
            self.mem_state_nodes.insert(mem.id, id);
            self.mem_nodes.insert(mem.id, id);
        }

        // Apply combinational memory writes on top of the memory base state before evaluating
        // combinational logic that may read from those memories.
        for ca in &self.m.comb {
            self.comb_map.insert(ca.signal, ca.value);
        }
        let mut comb_mem_ids: HashSet<MemId> = HashSet::new();
        for mem in &self.m.memories {
            let cwrites: Vec<&vf_ir::MemWrite> = self
                .m
                .comb_mem_writes
                .iter()
                .filter(|w| w.mem == mem.id)
                .collect();
            if !cwrites.is_empty() {
                comb_mem_ids.insert(mem.id);
                let sort = self.arr_sort(mem.addr_width, mem.data_width);
                let mut cur = self.mem_state_nodes[&mem.id];
                for mw in cwrites {
                    let addr = self.emit_expr(mw.addr);
                    let data = self.emit_expr(mw.data);
                    let en = self.emit_expr(mw.enable);
                    let wr = self.alloc();
                    let _ = writeln!(self.out, "{wr} write {sort} {cur} {addr} {data}");
                    let ite = self.alloc();
                    let _ = writeln!(self.out, "{ite} ite {sort} {en} {wr} {cur}");
                    cur = ite;
                }
                self.mem_nodes.insert(mem.id, cur);
            }
        }

        // Emit `mem.init` constraints on the base memory state at cycle 0 (`init_flag => read(state, addr) == val`).
        if let Some(iflag) = init_flag_state {
            let s1 = self.bv_sort(1);
            for mem in &self.m.memories {
                if mem.init.is_empty() {
                    continue;
                }
                let st = self.mem_state_nodes[&mem.id];
                let dsort = self.bv_sort(mem.data_width);
                for (addr, val) in &mem.init {
                    let ab = ConstBits::from_u64(mem.addr_width, *addr as u64);
                    let vw = if val.width == mem.data_width {
                        val.clone()
                    } else {
                        val.resize_zext(mem.data_width)
                    };
                    let an = self.emit_const(&ab);
                    let vn = self.emit_const(&vw);
                    let rd = self.alloc();
                    let _ = writeln!(self.out, "{rd} read {dsort} {st} {an}");
                    let eq = self.alloc();
                    let _ = writeln!(self.out, "{eq} eq {s1} {rd} {vn}");
                    let imp = self.alloc();
                    let _ = writeln!(self.out, "{imp} implies {s1} {iflag} {eq}");
                    let cid = self.alloc();
                    let _ = writeln!(self.out, "{cid} constraint {imp}");
                }
            }
        }

        // 3. Emit combinational definitions in topological order (on-demand via resolve_signal).
        for ca in &self.m.comb {
            let _ = self.resolve_signal(ca.signal);
        }

        // 4. Emit FF init and next nodes (deduplicated per signal).
        let mut emitted_ff_next: HashSet<SignalId> = HashSet::new();
        for ff in &self.m.ffs {
            if !emitted_ff_next.insert(ff.signal) {
                continue;
            }
            let state_id = self.sig_nodes[&ff.signal];
            let w = self.m.signal(ff.signal).width;
            let sort = self.bv_sort(w);
            if let Some(init) = &ff.init {
                let init_w = if init.width == w {
                    init.clone()
                } else {
                    init.resize_zext(w)
                };
                let c = self.emit_const(&init_w);
                let iid = self.alloc();
                let _ = writeln!(self.out, "{iid} init {sort} {state_id} {c}");
            }
            let next_val = self.emit_expr(ff.next);
            let nid = self.alloc();
            let _ = writeln!(self.out, "{nid} next {sort} {state_id} {next_val}");
        }

        // 5. Emit memory next transitions.
        for mem in &self.m.memories {
            let sort = self.arr_sort(mem.addr_width, mem.data_width);
            let state_id = self.mem_state_nodes[&mem.id];
            let seq_writes: Vec<&vf_ir::MemWrite> = self
                .m
                .mem_writes
                .iter()
                .filter(|w| w.mem == mem.id)
                .collect();
            // For pure combinational memories (no sequential writes), leave `next` unconstrained
            // (no `next` node) so the base state can vary freely each cycle just like `smt2.rs`.
            if comb_mem_ids.contains(&mem.id) && seq_writes.is_empty() {
                continue;
            }
            let mut cur = self.mem_nodes[&mem.id];
            for mw in seq_writes {
                let addr = self.emit_expr(mw.addr);
                let data = self.emit_expr(mw.data);
                let en = self.emit_expr(mw.enable);
                let wr = self.alloc();
                let _ = writeln!(self.out, "{wr} write {sort} {cur} {addr} {data}");
                let ite = self.alloc();
                let _ = writeln!(self.out, "{ite} ite {sort} {en} {wr} {cur}");
                cur = ite;
            }
            let nid = self.alloc();
            let _ = writeln!(self.out, "{nid} next {sort} {state_id} {cur}");
        }

        // 6. Emit properties: Assume -> constraint, Assert -> bad (en & !cond).
        let s1 = self.bv_sort(1);
        let mut assert_fails: Vec<(String, usize)> = Vec::new();
        for (idx, p) in self.m.properties.iter().enumerate() {
            let en = self.emit_expr(p.en);
            let cond = self.emit_expr(p.cond);
            let sym = sanitize_btor_sym(&p.name);
            match p.kind {
                PropertyKind::Assume => {
                    let imp = self.alloc();
                    let _ = writeln!(self.out, "{imp} implies {s1} {en} {cond}");
                    let cid = self.alloc();
                    let _ = writeln!(self.out, "{cid} constraint {imp} ; {sym}");
                }
                PropertyKind::Assert => {
                    let ncond = self.alloc();
                    let _ = writeln!(self.out, "{ncond} not {s1} {cond}");
                    let fail = self.alloc();
                    let _ = writeln!(self.out, "{fail} and {s1} {en} {ncond}");
                    if self.combine_bad {
                        assert_fails.push((sym, fail));
                    } else {
                        let bid = self.alloc();
                        let _ = writeln!(self.out, "{bid} bad {fail} ; {sym}");
                    }
                }
                PropertyKind::Cover => {
                    let hit = self.alloc();
                    let _ = writeln!(self.out, "{hit} and {s1} {en} {cond}");
                    let _ = writeln!(self.out, "; cover {sym} = node {hit}");
                }
                PropertyKind::Fair => {
                    // Consistent with `live.rs`: fairness requires `en && cond` infinitely often.
                    let active = self.alloc();
                    let _ = writeln!(self.out, "{active} and {s1} {en} {cond}");
                    let fid = self.alloc();
                    let _ = writeln!(self.out, "{fid} fair {active} ; {sym}");
                }
                PropertyKind::Live => {
                    // Counterexample to `GF (!en || cond)` is `FG (en && !cond)`.
                    // Encode FG(not_hit) in BTOR2 via a nondeterministic latched trigger:
                    //   trig(0) = 0, trig(t+1) = trig(t) || pi_trig(t)
                    //   constraint (trig => not_hit)
                    //   justice 1 trig
                    let ncond = self.alloc();
                    let _ = writeln!(self.out, "{ncond} not {s1} {cond}");
                    let not_hit = self.alloc();
                    let _ = writeln!(self.out, "{not_hit} and {s1} {en} {ncond}");
                    let trig_pi = self.alloc();
                    let _ = writeln!(self.out, "{trig_pi} input {s1} $vf_fg_pi_{idx}");
                    let trig_st = self.alloc();
                    let _ = writeln!(self.out, "{trig_st} state {s1} $vf_fg_st_{idx}");
                    let trig_init = self.alloc();
                    let _ = writeln!(
                        self.out,
                        "{trig_init} init {s1} {trig_st} {}",
                        c1_zero.unwrap()
                    );
                    let trig_next = self.alloc();
                    let _ = writeln!(self.out, "{trig_next} or {s1} {trig_st} {trig_pi}");
                    let trig_n = self.alloc();
                    let _ = writeln!(self.out, "{trig_n} next {s1} {trig_st} {trig_next}");
                    let guard = self.alloc();
                    let _ = writeln!(self.out, "{guard} implies {s1} {trig_st} {not_hit}");
                    let cid = self.alloc();
                    let _ = writeln!(self.out, "{cid} constraint {guard}");
                    let jid = self.alloc();
                    let _ = writeln!(self.out, "{jid} justice 1 {trig_st} ; {sym}");
                }
            }
        }

        if self.combine_bad && !assert_fails.is_empty() {
            let mut acc = assert_fails[0].1;
            for &(_, f) in &assert_fails[1..] {
                let or_n = self.alloc();
                let _ = writeln!(self.out, "{or_n} or {s1} {acc} {f}");
                acc = or_n;
            }
            let bid = self.alloc();
            let _ = writeln!(self.out, "{bid} bad {acc} ; combined_asserts");
        }

        std::mem::take(&mut self.out)
    }

    fn resolve_signal(&mut self, s: SignalId) -> usize {
        if let Some(&id) = self.sig_nodes.get(&s) {
            return id;
        }
        if !self.visiting_sigs.contains(&s) {
            if let Some(&rhs) = self.comb_map.get(&s) {
                self.visiting_sigs.insert(s);
                let val = self.emit_expr(rhs);
                self.visiting_sigs.remove(&s);
                if let Some(&cycle_in) = self.sig_nodes.get(&s) {
                    let s1 = self.bv_sort(1);
                    let eq = self.alloc();
                    let _ = writeln!(self.out, "{eq} eq {s1} {cycle_in} {val}");
                    let cid = self.alloc();
                    let _ = writeln!(self.out, "{cid} constraint {eq}");
                    return cycle_in;
                }
                self.sig_nodes.insert(s, val);
                return val;
            }
        }
        let sort = self.bv_sort(self.m.signal(s).width);
        let id = self.alloc();
        let _ = writeln!(
            self.out,
            "{id} input {sort} {}",
            sanitize_btor_sym(&self.m.signal(s).name)
        );
        self.sig_nodes.insert(s, id);
        id
    }

    fn emit_expr(&mut self, id: ExprId) -> usize {
        if let Some(&n) = self.expr_nodes.get(&id) {
            return n;
        }
        let w = self.m.width(id);
        let sort = self.bv_sort(w);
        let res = match &self.m.expr(id).kind {
            ExprKind::Const(c) => self.emit_const(c),
            ExprKind::Signal(s) => self.resolve_signal(*s),
            ExprKind::Not(a) => {
                let a = self.emit_expr(*a);
                let n = self.alloc();
                let _ = writeln!(self.out, "{n} not {sort} {a}");
                n
            }
            ExprKind::Neg(a) => {
                let a = self.emit_expr(*a);
                let n = self.alloc();
                let _ = writeln!(self.out, "{n} neg {sort} {a}");
                n
            }
            ExprKind::RedAnd(a) => {
                let a = self.emit_expr(*a);
                let n = self.alloc();
                let _ = writeln!(self.out, "{n} redand {sort} {a}");
                n
            }
            ExprKind::RedOr(a) => {
                let a = self.emit_expr(*a);
                let n = self.alloc();
                let _ = writeln!(self.out, "{n} redor {sort} {a}");
                n
            }
            ExprKind::RedXor(a) => {
                let a = self.emit_expr(*a);
                let n = self.alloc();
                let _ = writeln!(self.out, "{n} redxor {sort} {a}");
                n
            }
            ExprKind::Add(a, b) => self.bin("add", sort, *a, *b),
            ExprKind::Sub(a, b) => self.bin("sub", sort, *a, *b),
            ExprKind::Mul(a, b) => self.bin("mul", sort, *a, *b),
            ExprKind::UDiv(a, b) => self.bin("udiv", sort, *a, *b),
            ExprKind::SDiv(a, b) => self.bin("sdiv", sort, *a, *b),
            ExprKind::UMod(a, b) => self.bin("urem", sort, *a, *b),
            ExprKind::SMod(a, b) => self.bin("srem", sort, *a, *b),
            ExprKind::And(a, b) => self.bin("and", sort, *a, *b),
            ExprKind::Or(a, b) => self.bin("or", sort, *a, *b),
            ExprKind::Xor(a, b) => self.bin("xor", sort, *a, *b),
            ExprKind::Shl(a, b) => self.bin("sll", sort, *a, *b),
            ExprKind::Lshr(a, b) => self.bin("srl", sort, *a, *b),
            ExprKind::Ashr(a, b) => self.bin("sra", sort, *a, *b),
            ExprKind::Eq(a, b) => self.bin("eq", sort, *a, *b),
            ExprKind::Ne(a, b) => self.bin("neq", sort, *a, *b),
            ExprKind::Ult(a, b) => self.bin("ult", sort, *a, *b),
            ExprKind::Ule(a, b) => self.bin("ulte", sort, *a, *b),
            ExprKind::Slt(a, b) => self.bin("slt", sort, *a, *b),
            ExprKind::Sle(a, b) => self.bin("slte", sort, *a, *b),
            ExprKind::Mux {
                cond,
                then_val,
                else_val,
            } => {
                let c = self.emit_expr(*cond);
                let t = self.emit_expr(*then_val);
                let e = self.emit_expr(*else_val);
                let n = self.alloc();
                let _ = writeln!(self.out, "{n} ite {sort} {c} {t} {e}");
                n
            }
            ExprKind::Concat(parts) => {
                let mut acc = self.emit_expr(parts[0]);
                let mut acc_w = self.m.width(parts[0]);
                for &p in &parts[1..] {
                    let pn = self.emit_expr(p);
                    acc_w += self.m.width(p);
                    let cs = self.bv_sort(acc_w);
                    let n = self.alloc();
                    let _ = writeln!(self.out, "{n} concat {cs} {acc} {pn}");
                    acc = n;
                }
                acc
            }
            ExprKind::Slice { expr, hi, lo } => {
                let e = self.emit_expr(*expr);
                let n = self.alloc();
                let _ = writeln!(self.out, "{n} slice {sort} {e} {hi} {lo}");
                n
            }
            ExprKind::Zext { expr, width } => {
                let ew = self.m.width(*expr);
                let e = self.emit_expr(*expr);
                if *width > ew {
                    let extra = *width - ew;
                    let n = self.alloc();
                    let _ = writeln!(self.out, "{n} uext {sort} {e} {extra}");
                    n
                } else if *width == ew {
                    e
                } else {
                    let n = self.alloc();
                    let _ = writeln!(self.out, "{n} slice {sort} {e} {} 0", width.saturating_sub(1));
                    n
                }
            }
            ExprKind::Sext { expr, width } => {
                let ew = self.m.width(*expr);
                let e = self.emit_expr(*expr);
                if *width > ew {
                    let extra = *width - ew;
                    let n = self.alloc();
                    let _ = writeln!(self.out, "{n} sext {sort} {e} {extra}");
                    n
                } else if *width == ew {
                    e
                } else {
                    let n = self.alloc();
                    let _ = writeln!(self.out, "{n} slice {sort} {e} {} 0", width.saturating_sub(1));
                    n
                }
            }
            ExprKind::MemRead { mem, addr } => {
                let mnode = self.mem_nodes[mem];
                let a = self.emit_expr(*addr);
                let n = self.alloc();
                let _ = writeln!(self.out, "{n} read {sort} {mnode} {a}");
                n
            }
        };
        self.expr_nodes.insert(id, res);
        res
    }

    fn bin(&mut self, op: &str, sort: usize, a: ExprId, b: ExprId) -> usize {
        let a = self.emit_expr(a);
        let b = self.emit_expr(b);
        let n = self.alloc();
        let _ = writeln!(self.out, "{n} {op} {sort} {a} {b}");
        n
    }
}
