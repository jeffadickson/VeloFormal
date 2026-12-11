use anyhow::{anyhow, bail, Context, Result};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use vf_ir::{ConstBits, Module};

use crate::smt2::sig_name;

/// Cooperative + immediate child-process cancellation token shared across portfolio workers.
/// Calling [`CancelToken::cancel`] immediately kills and reaps every registered solver subprocess
/// (`z3`, `bitwuzla`, `cvc5`, `yosys-abc`), unblocking any worker mid-query in < 1 ms with zero zombies.
#[derive(Default)]
pub struct CancelToken {
    cancelled: AtomicBool,
    children: Mutex<Vec<Arc<Mutex<Option<Child>>>>>,
}

impl CancelToken {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Register a spawned child process. If already cancelled, kills and reaps it immediately.
    pub fn register(&self, mut child: Child) -> Arc<Mutex<Option<Child>>> {
        if self.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Arc::new(Mutex::new(None));
        }
        let slot = Arc::new(Mutex::new(Some(child)));
        if let Ok(mut list) = self.children.lock() {
            // Reclaim completed/dropped slots so long-lived tokens don't leak memory.
            list.retain(|s| s.lock().map(|g| g.is_some()).unwrap_or(false));
            if self.is_cancelled() {
                if let Ok(mut guard) = slot.lock() {
                    if let Some(mut c) = guard.take() {
                        let _ = c.kill();
                        let _ = c.wait();
                    }
                }
            } else {
                list.push(Arc::clone(&slot));
            }
        }
        slot
    }

    /// Signal cancellation and immediately terminate + reap all registered child processes.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let drained = if let Ok(mut list) = self.children.lock() {
            std::mem::take(&mut *list)
        } else {
            Vec::new()
        };
        for slot in drained {
            if let Ok(mut guard) = slot.lock() {
                if let Some(mut c) = guard.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SatResult {
    Sat,
    Unsat,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct TraceFrame {
    pub step: usize,
    pub values: Vec<(String, ConstBits)>,
}

/// Resolve a solver binary name on `PATH`, falling back to `$HOME/.local/bin/<bin>`.
pub fn resolve_solver_bin(solver_bin: &str) -> String {
    let p = std::path::Path::new(solver_bin);
    if p.components().count() > 1 {
        return solver_bin.to_string();
    }
    let lower = solver_bin.to_ascii_lowercase();
    let win_exts: Vec<String> = if cfg!(windows)
        && !lower.ends_with(".exe")
        && !lower.ends_with(".cmd")
        && !lower.ends_with(".bat")
    {
        vec![
            format!("{solver_bin}.exe"),
            format!("{solver_bin}.cmd"),
            format!("{solver_bin}.bat"),
        ]
    } else {
        Vec::new()
    };
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(solver_bin);
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
            for ext in &win_exts {
                let cand_ext = dir.join(ext);
                if cand_ext.is_file() {
                    return cand_ext.to_string_lossy().into_owned();
                }
            }
        }
    }
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"));
    if let Ok(home) = home {
        let local_dir = std::path::PathBuf::from(&home).join(".local/bin");
        let local = local_dir.join(solver_bin);
        if local.is_file() {
            return local.to_string_lossy().into_owned();
        }
        for ext in &win_exts {
            let local_ext = local_dir.join(ext);
            if local_ext.is_file() {
                return local_ext.to_string_lossy().into_owned();
            }
        }
    }
    solver_bin.to_string()
}

/// Returns true if `solver_bin` exists on `PATH`, in `$HOME/.local/bin`, or at an explicit path.
pub fn is_solver_available(solver_bin: &str) -> bool {
    let resolved = resolve_solver_bin(solver_bin);
    let rp = std::path::Path::new(&resolved);
    if std::path::Path::new(solver_bin).components().count() <= 1 && rp.components().count() <= 1 {
        return false;
    }
    rp.is_file()
}

pub struct SmtSolver {
    child: Arc<Mutex<Option<Child>>>,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    cancel: Option<Arc<CancelToken>>,
    is_z3: bool,
    is_quantified: bool,
    bytes_sent: usize,
}

impl SmtSolver {
    pub fn spawn(solver_bin: &str) -> Result<Self> {
        Self::spawn_with_cancel(solver_bin, None)
    }

    pub fn spawn_with_cancel(solver_bin: &str, cancel: Option<Arc<CancelToken>>) -> Result<Self> {
        if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
            bail!("solver cancelled before spawn");
        }
        let resolved_bin = resolve_solver_bin(solver_bin);
        let mut cmd = Command::new(&resolved_bin);
        let lower_bin = solver_bin.to_ascii_lowercase();
        let is_z3 = if lower_bin.contains("bitwuzla") {
            cmd.args(["--lang", "smt2", "--produce-models"]);
            false
        } else if lower_bin.contains("cvc5") {
            cmd.args(["--incremental", "--lang", "smt2", "--produce-models"]);
            false
        } else if lower_bin.contains("boolector") {
            cmd.args(["--smt2", "--incremental", "--model-gen"]);
            false
        } else if lower_bin.contains("yices") {
            cmd.args(["--incremental"]);
            false
        } else {
            // Z3 default
            cmd.args(["-in", "-smt2"]);
            true
        };
        vf_ir::log::debug(
            "smt",
            format_args!("spawn solver `{resolved_bin}` (requested `{solver_bin}`)"),
        );
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to spawn SMT solver '{solver_bin}'"))?;

        let stdin = child.stdin.take().ok_or_else(|| anyhow!("missing solver stdin"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| anyhow!("missing solver stdout"))?,
        );
        let slot = match &cancel {
            Some(tok) => tok.register(child),
            None => Arc::new(Mutex::new(Some(child))),
        };
        Ok(Self {
            child: slot,
            stdin,
            stdout,
            cancel,
            is_z3,
            is_quantified: false,
            bytes_sent: 0,
        })
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.is_cancelled())
    }

    pub fn send(&mut self, smt: &str) -> Result<()> {
        if smt.contains("(set-logic ALL)") {
            self.is_quantified = true;
        } else if smt.contains("(set-logic ") {
            self.is_quantified = false;
        }
        self.bytes_sent += smt.len();
        self.stdin.write_all(smt.as_bytes())?;
        self.stdin.flush()?;
        Ok(())
    }

    pub fn push(&mut self) -> Result<()> {
        self.send("(push 1)\n")
    }

    pub fn pop(&mut self) -> Result<()> {
        self.send("(pop 1)\n")
    }

    pub fn reset(&mut self) -> Result<()> {
        self.bytes_sent = 0;
        self.is_quantified = false;
        self.send("(reset)\n")
    }

    pub fn check_sat(&mut self) -> Result<SatResult> {
        let t0 = if vf_ir::log::is_debug() {
            Some(std::time::Instant::now())
        } else {
            None
        };
        // On large quantifier-free BV/ABV formulas (>= 64 KB), Z3's `or-else qfbv smt` tactic
        // enables full preprocessing (`solve-eqs` + `qfbv`), avoiding multi-minute stalls on deep
        // FIFO/UART unrollings, while keeping quantified `ALL` formulas on plain `(check-sat)`.
        let used_tactic = self.is_z3 && !self.is_quantified && self.bytes_sent >= 65_536;
        if used_tactic {
            self.send("(check-sat-using (or-else qfbv smt))\n")?;
        } else {
            self.send("(check-sat)\n")?;
        }
        let line = self.read_nonempty_line()?;
        let res = match line.trim() {
            "sat" => SatResult::Sat,
            "unsat" => SatResult::Unsat,
            "unknown" => SatResult::Unknown,
            other => bail!("unexpected solver response to (check-sat): {other}"),
        };
        if let Some(start) = t0 {
            vf_ir::log::debug(
                "smt",
                format_args!(
                    "{} -> {:?} ({:.1} ms, {} KB sent)",
                    if used_tactic {
                        "check-sat-using(qfbv|smt)"
                    } else {
                        "check-sat"
                    },
                    res,
                    start.elapsed().as_secs_f64() * 1000.0,
                    self.bytes_sent / 1024
                ),
            );
        }
        Ok(res)
    }

    /// Incremental assumption-based satisfiability check (preserves learned clauses across queries).
    pub fn check_sat_assuming(&mut self, assumptions: &[&str]) -> Result<SatResult> {
        let mut cmd = String::from("(check-sat-assuming (");
        for a in assumptions {
            cmd.push(' ');
            cmd.push_str(a);
        }
        cmd.push_str("))\n");
        self.send(&cmd)?;
        let line = self.read_nonempty_line()?;
        match line.trim() {
            "sat" => Ok(SatResult::Sat),
            "unsat" => Ok(SatResult::Unsat),
            "unknown" => Ok(SatResult::Unknown),
            other => bail!("unexpected solver response to (check-sat-assuming): {other}"),
        }
    }

    /// Query raw string values for a list of SMT terms from the current SAT model.
    pub fn get_raw_values(&mut self, terms: &[String]) -> Result<Vec<(String, String)>> {
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = String::from("(get-value (");
        for t in terms {
            query.push(' ');
            query.push_str(t);
        }
        query.push_str("))\n");
        self.send(&query)?;
        let resp = self.read_balanced_sexp()?;
        parse_get_value(&resp)
    }

    pub fn extract_trace(&mut self, m: &Module, steps: usize) -> Result<Vec<TraceFrame>> {
        let mut frames = Vec::with_capacity(steps);
        for t in 0..steps {
            let mut values = Vec::with_capacity(m.signals.len());
            if m.signals.is_empty() {
                frames.push(TraceFrame { step: t, values });
                continue;
            }
            let mut query = String::from("(get-value (");
            for s in &m.signals {
                query.push(' ');
                query.push_str(&sig_name(s.id, t));
            }
            query.push_str("))\n");
            self.send(&query)?;
            let resp = self.read_balanced_sexp()?;
            let parsed_map: std::collections::HashMap<String, String> =
                parse_get_value(&resp)?.into_iter().collect();
            for s in &m.signals {
                let key = sig_name(s.id, t);
                let bits = match parsed_map.get(&key) {
                    Some(v) => parse_smt_bv(v, s.width)?,
                    None => ConstBits::zero(s.width),
                };
                values.push((s.name.clone(), bits));
            }
            frames.push(TraceFrame { step: t, values });
        }
        Ok(frames)
    }

    fn read_nonempty_line(&mut self) -> Result<String> {
        let mut line = String::new();
        loop {
            line.clear();
            let n = self.stdout.read_line(&mut line)?;
            if n == 0 {
                bail!("SMT solver closed stdout unexpectedly");
            }
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
    }

    fn read_balanced_sexp(&mut self) -> Result<String> {
        let mut buf = String::new();
        let mut depth: i32 = 0;
        let mut started = false;
        let mut in_string = false;
        let mut in_quoted_sym = false;
        loop {
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line)?;
            if n == 0 {
                bail!("SMT solver closed stdout while reading S-expression");
            }
            let mut chars = line.chars().peekable();
            while let Some(ch) = chars.next() {
                if in_string {
                    if ch == '"' {
                        if chars.peek() == Some(&'"') {
                            let _ = chars.next();
                        } else {
                            in_string = false;
                        }
                    }
                    continue;
                }
                if in_quoted_sym {
                    if ch == '|' {
                        in_quoted_sym = false;
                    }
                    continue;
                }
                match ch {
                    ';' => break, // SMT-LIB2 comment to end of line
                    '"' => in_string = true,
                    '|' => in_quoted_sym = true,
                    '(' => {
                        depth += 1;
                        started = true;
                    }
                    ')' => {
                        depth -= 1;
                    }
                    _ => {}
                }
            }
            buf.push_str(&line);
            if started && !in_string && !in_quoted_sym && depth <= 0 {
                return Ok(buf);
            }
        }
    }
}

impl Drop for SmtSolver {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"(exit)\n");
        let _ = self.stdin.flush();
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut c) = guard.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

fn parse_get_value(sexp: &str) -> Result<Vec<(String, String)>> {
    // Parse `((s0_t0 #b0000) (s1_t0 #x0f) (s2_t0 (_ bv5 8)) ...)`
    let trimmed = sexp.trim();
    if trimmed.starts_with("(error") {
        bail!("SMT solver error in (get-value): {trimmed}");
    }
    let mut out = Vec::new();
    let tokens: Vec<String> = tokenize_sexp(trimmed);
    if tokens.len() < 2 || tokens[0] != "(" {
        return Ok(out);
    }
    let mut i = 1; // skip outer '('
    while i < tokens.len() {
        if tokens[i] == ")" {
            break;
        }
        if tokens[i] != "(" {
            i += 1;
            continue;
        }
        i += 1; // skip entry '('
        let Some((key, next_i)) = consume_sexp_atom_or_list(&tokens, i) else {
            break;
        };
        let Some((val, after_val)) = consume_sexp_atom_or_list(&tokens, next_i) else {
            break;
        };
        out.push((key, val));
        i = after_val;
        if i < tokens.len() && tokens[i] == ")" {
            i += 1;
        }
    }
    Ok(out)
}

fn consume_sexp_atom_or_list(tokens: &[String], start: usize) -> Option<(String, usize)> {
    if start >= tokens.len() {
        return None;
    }
    if tokens[start] != "(" {
        return Some((tokens[start].clone(), start + 1));
    }
    let mut depth = 0usize;
    let mut out = String::new();
    let mut i = start;
    while i < tokens.len() {
        let t = &tokens[i];
        if t == "(" {
            if !out.is_empty() && !out.ends_with('(') {
                out.push(' ');
            }
            out.push('(');
            depth += 1;
        } else if t == ")" {
            out.push(')');
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some((out, i + 1));
            }
        } else {
            if !out.is_empty() && !out.ends_with('(') {
                out.push(' ');
            }
            out.push_str(t);
        }
        i += 1;
    }
    Some((out, i))
}

fn tokenize_sexp(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            ';' => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '"' => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                let mut lit = String::from("\"");
                while let Some(c) = chars.next() {
                    lit.push(c);
                    if c == '"' {
                        if chars.peek() == Some(&'"') {
                            lit.push(chars.next().unwrap());
                        } else {
                            break;
                        }
                    }
                }
                tokens.push(lit);
            }
            '|' => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                let mut sym = String::from("|");
                for c in chars.by_ref() {
                    sym.push(c);
                    if c == '|' {
                        break;
                    }
                }
                tokens.push(sym);
            }
            '(' | ')' => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                tokens.push(ch.to_string());
            }
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn parse_smt_bv(lit: &str, width: u32) -> Result<ConstBits> {
    let trimmed = lit.trim();
    if let Some(bin) = trimmed.strip_prefix("#b") {
        if bin.is_empty() || !bin.bytes().all(|b| b == b'0' || b == b'1') {
            bail!("invalid binary SMT-LIB2 bitvector literal: {lit}");
        }
        let c = ConstBits::new(bin.len() as u32, bin);
        return Ok(c.resize_zext(width));
    }
    if let Some(hex) = trimmed.strip_prefix("#x") {
        if hex.is_empty() {
            bail!("empty hex SMT-LIB2 bitvector literal: {lit}");
        }
        let mut bits = String::with_capacity(hex.len() * 4);
        for ch in hex.chars() {
            let v = ch
                .to_digit(16)
                .ok_or_else(|| anyhow!("invalid hex digit in SMT value: {lit}"))?;
            bits.push_str(&format!("{v:04b}"));
        }
        let c = ConstBits::new(bits.len() as u32, bits);
        return Ok(c.resize_zext(width));
    }
    if let Some(inner) = trimmed.strip_prefix("(_ bv").and_then(|s| s.strip_suffix(')')) {
        let mut parts = inner.split_whitespace();
        let dec_str = parts
            .next()
            .ok_or_else(|| anyhow!("missing decimal value in SMT bv literal: {lit}"))?;
        let lit_w: u32 = parts
            .next()
            .ok_or_else(|| anyhow!("missing width in SMT bv literal: {lit}"))?
            .parse()
            .with_context(|| format!("invalid width in SMT bv literal: {lit}"))?;
        let bits = decimal_str_to_bits(dec_str, lit_w)?;
        let c = ConstBits::new(lit_w, bits);
        return Ok(c.resize_zext(width));
    }
    if trimmed == "true" {
        return Ok(ConstBits::from_u64(width, 1));
    }
    if trimmed == "false" {
        return Ok(ConstBits::zero(width));
    }
    bail!("unsupported SMT-LIB2 bitvector literal: {lit}")
}

/// Convert an arbitrary-precision non-negative decimal string to an MSB-first binary string of `width` bits.
fn decimal_str_to_bits(dec: &str, width: u32) -> Result<String> {
    if dec.is_empty() || !dec.bytes().all(|b| b.is_ascii_digit()) {
        bail!("invalid decimal integer in SMT bitvector: {dec}");
    }
    let mut digits: Vec<u8> = dec.bytes().map(|b| b - b'0').collect();
    let mut rev_bits = Vec::with_capacity(width as usize);
    for _ in 0..width {
        let mut rem = 0u8;
        for d in &mut digits {
            let cur = rem * 10 + *d;
            *d = cur / 2;
            rem = cur % 2;
        }
        rev_bits.push(if rem == 1 { b'1' } else { b'0' });
    }
    rev_bits.reverse();
    Ok(String::from_utf8(rev_bits).unwrap())
}

/// Persistent incremental SMT worker pool keeping warm `z3`/`bitwuzla`/`cvc5` processes
/// across queries using `(reset)` to eliminate repeated OS subprocess-spawn overhead.
pub struct SmtSolverPool {
    solver_bin: String,
    max_idle: usize,
    idle: Mutex<Vec<SmtSolver>>,
}

impl SmtSolverPool {
    pub fn new(solver_bin: impl Into<String>, max_idle: usize) -> Self {
        Self {
            solver_bin: solver_bin.into(),
            max_idle: max_idle.max(1),
            idle: Mutex::new(Vec::new()),
        }
    }

    pub fn checkout(&self) -> Result<SmtSolver> {
        if let Ok(mut guard) = self.idle.lock() {
            if let Some(s) = guard.pop() {
                return Ok(s);
            }
        }
        SmtSolver::spawn(&self.solver_bin)
    }

    pub fn checkin(&self, mut solver: SmtSolver) {
        if solver.is_cancelled() {
            return;
        }
        // Only pool solvers known to support `(reset)`.
        if self.solver_bin.to_ascii_lowercase().contains("boolector") {
            return;
        }
        if solver.reset().is_err() {
            return;
        }
        if let Ok(mut guard) = self.idle.lock() {
            if guard.len() < self.max_idle {
                guard.push(solver);
            }
        }
    }
}

