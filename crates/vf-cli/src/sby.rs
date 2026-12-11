use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use vf_engine::bmc::{run_bmc, BmcConfig, BmcOutcome};
use vf_engine::cover::{run_cover, CoverConfig};
use vf_engine::kind::{run_kinduction, ProveConfig, ProveOutcome};
use vf_engine::live::{LiveConfig, LiveOutcome};
use vf_engine::pdr::{run_pdr, PdrConfig};
use vf_ir::passes::{
    async2sync, clk2fflogic, has_multiple_clocks, sync_single_clock_props, ChformalAction,
};
use vf_ir::{Module, PropertyKind};
use vf_slang::{compile_to_ir, CompileOptions};
use vf_smt::vcd;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SbyMode {
    Bmc,
    Prove,
    Cover,
    Live,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SbyEngine {
    SmtBmc { solver: String, unique: bool },
    AbcPdr,
    Btor { solver: vf_engine::btor_engine::BtorSolver },
}

#[derive(Debug, Clone)]
pub enum ScriptPass {
    Chformal {
        filters: Vec<PropertyKind>,
        prefix: Option<String>,
        action: ChformalAction,
    },
    Async2Sync,
    Clk2FfLogic,
    Cutpoint(String),
}

#[derive(Debug, Clone)]
pub struct SbyTaskConfig {
    pub name: String,
    pub mode: SbyMode,
    pub depth: usize,
    pub skip: usize,
    pub append: usize,
    pub multiclock: bool,
    pub expect: HashSet<String>,
    pub engines: Vec<SbyEngine>,
    pub passes: Vec<ScriptPass>,
    pub compile: CompileOptions,
    pub inline_files: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct SbyTaskResult {
    pub task: String,
    pub status: String,
    pub expected_ok: bool,
    pub detail: String,
    pub vcd_files: Vec<PathBuf>,
}

/// Parse a SymbiYosys `.sby` file (including `[tasks]`, conditional tags, `[file <name>]`
/// inline files, `[options]`, `[engines]`, `[script]`, `[files]`) into per-task configs.
pub fn parse_sby_tasks(path: &Path) -> Result<Vec<SbyTaskConfig>> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read .sby file {}", path.display()))?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));

    // Pass 1: split into raw sections (preserving `[file <name>]` verbatim!).
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut cur_section: Option<String> = None;
    let mut cur_lines: Vec<String> = Vec::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.starts_with("[[") {
            if let Some(sec) = cur_section.take() {
                sections.push((sec, std::mem::take(&mut cur_lines)));
            }
            cur_section = Some(trimmed[1..trimmed.len() - 1].trim().to_string());
        } else if cur_section.is_some() {
            cur_lines.push(raw_line.to_string());
        }
    }
    if let Some(sec) = cur_section {
        sections.push((sec, cur_lines));
    }

    // Collect tasks from `[tasks]` (if omitted, create a single default task).
    let mut tasks: Vec<(String, HashSet<String>)> = Vec::new();
    for (sec, lines) in &sections {
        if sec.eq_ignore_ascii_case("tasks") {
            for raw in lines {
                let line = strip_comment(raw);
                if line.is_empty() {
                    continue;
                }
                let parts: Vec<&str> = line.split_whitespace().collect();
                let name = parts[0].to_string();
                let mut tags: HashSet<String> = parts.iter().map(|s| s.to_string()).collect();
                tags.insert(name.clone());
                tasks.push((name, tags));
            }
        }
    }
    if tasks.is_empty() {
        tasks.push(("default".to_string(), HashSet::new()));
    }

    // Build config for each task.
    let mut configs = Vec::with_capacity(tasks.len());
    for (task_name, tags) in tasks {
        let mut mode = SbyMode::Bmc;
        let mut depth = 20usize;
        let mut skip = 0usize;
        let mut append = 0usize;
        let mut multiclock = false;
        let mut expect: HashSet<String> = ["PASS".to_string()].into_iter().collect();
        let mut engines: Vec<SbyEngine> = Vec::new();
        let mut passes: Vec<ScriptPass> = Vec::new();
        let mut top: Option<String> = None;
        let mut files: Vec<PathBuf> = Vec::new();
        let mut include_dirs: Vec<PathBuf> = vec![base_dir.to_path_buf()];
        let mut defines: Vec<String> = Vec::new();
        let mut params: Vec<String> = Vec::new();
        let mut inline_files: HashMap<String, String> = HashMap::new();

        for (sec, lines) in &sections {
            let sec_lower = sec.to_ascii_lowercase();
            if let Some(rest) = sec.strip_prefix("file ") {
                let fname = rest.trim().to_string();
                let mut content = lines.join("\n");
                content.push('\n');
                inline_files.insert(fname, content);
                continue;
            }
            let expanded_lines = if matches!(sec_lower.as_str(), "options" | "engines" | "script" | "files") {
                expand_pycode_blocks(lines, &task_name, &tags)?
            } else {
                lines.clone()
            };
            match sec_lower.as_str() {
                "options" => {
                    for line in filter_section_lines(&expanded_lines, &tags) {
                        let parts: Vec<&str> = line.split_whitespace().collect();
                        match parts.as_slice() {
                            ["mode", "bmc"] => mode = SbyMode::Bmc,
                            ["mode", "prove"] => mode = SbyMode::Prove,
                            ["mode", "cover"] => mode = SbyMode::Cover,
                            ["mode", "live"] => mode = SbyMode::Live,
                            ["mode", other] => bail!("unsupported .sby mode '{other}'"),
                            ["depth", n] => depth = n.parse().context("invalid .sby depth")?,
                            ["skip", n] => skip = n.parse().context("invalid .sby skip")?,
                            ["append", n] => append = n.parse().context("invalid .sby append")?,
                            ["multiclock", "on"] => multiclock = true,
                            ["multiclock", "off"] => multiclock = false,
                            ["expect", rest @ ..] => {
                                expect.clear();
                                for tok in rest {
                                    for item in tok.split(',') {
                                        let up = item.trim().to_ascii_uppercase();
                                        if !up.is_empty() {
                                            expect.insert(up);
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "engines" => {
                    for line in filter_section_lines(&expanded_lines, &tags) {
                        let parts: Vec<&str> = line.split_whitespace().collect();
                        if parts.is_empty() {
                            continue;
                        }
                        if parts[0] == "abc" && parts.get(1).copied() == Some("pdr") {
                            if !engines.contains(&SbyEngine::AbcPdr) {
                                engines.push(SbyEngine::AbcPdr);
                            }
                        } else if parts[0] == "btor" {
                            let btor_kind = match parts.get(1).copied() {
                                Some("pono") => Some(vf_engine::btor_engine::BtorSolver::PonoIc3ia),
                                Some("avr") => Some(vf_engine::btor_engine::BtorSolver::Avr),
                                Some("btormc") => Some(vf_engine::btor_engine::BtorSolver::Btormc),
                                _ => None,
                            };
                            if let Some(bk) = btor_kind {
                                let bin_name = match bk {
                                    vf_engine::btor_engine::BtorSolver::PonoIc3ia
                                    | vf_engine::btor_engine::BtorSolver::PonoKind => "pono",
                                    vf_engine::btor_engine::BtorSolver::Avr => "avr",
                                    _ => "btormc",
                                };
                                if vf_smt::solver::is_solver_available(bin_name) {
                                    let eng = SbyEngine::Btor { solver: bk };
                                    if !engines.contains(&eng) {
                                        engines.push(eng);
                                    }
                                    continue;
                                }
                            }
                            let eng = SbyEngine::SmtBmc {
                                solver: "z3".to_string(),
                                unique: false,
                            };
                            if !engines.contains(&eng) {
                                engines.push(eng);
                            }
                        } else if parts[0] == "smtbmc" {
                            let mut solver = "z3".to_string();
                            let mut unique = false;
                            for &tok in &parts[1..] {
                                if tok == "--unique" {
                                    unique = true;
                                } else if tok == "z3"
                                    || tok == "bitwuzla"
                                    || tok == "cvc5"
                                {
                                    solver = tok.to_string();
                                } else if tok == "boolector" {
                                    if vf_smt::solver::is_solver_available("bitwuzla") {
                                        solver = "bitwuzla".to_string();
                                    } else {
                                        solver = "z3".to_string();
                                    }
                                }
                            }
                            let eng = SbyEngine::SmtBmc { solver, unique };
                            if !engines.contains(&eng) {
                                engines.push(eng);
                            }
                        }
                    }
                }
                "script" => {
                    for line in filter_section_lines(&expanded_lines, &tags) {
                        let parts: Vec<&str> = line.split_whitespace().collect();
                        if parts.is_empty() {
                            continue;
                        }
                        match parts[0] {
                            "prep" | "hierarchy" => {
                                let mut i = 1;
                                while i < parts.len() {
                                    if parts[i] == "-top" && i + 1 < parts.len() {
                                        top = Some(parts[i + 1].to_string());
                                        i += 2;
                                    } else if parts[i] == "-chparam" && i + 2 < parts.len() {
                                        params.push(format!("{}={}", parts[i + 1], parts[i + 2]));
                                        i += 3;
                                    } else {
                                        i += 1;
                                    }
                                }
                            }
                            "read" | "read_verilog" => {
                                let mut i = 1;
                                while i < parts.len() {
                                    if (parts[i] == "-define" || parts[i] == "-D")
                                        && i + 1 < parts.len()
                                    {
                                        defines.push(parts[i + 1].to_string());
                                        i += 2;
                                    } else if let Some(def) = parts[i].strip_prefix("-D") {
                                        if !def.is_empty() {
                                            defines.push(def.to_string());
                                        }
                                        i += 1;
                                    } else {
                                        i += 1;
                                    }
                                }
                            }
                            "chparam" => {
                                let mut i = 1;
                                while i < parts.len() {
                                    if parts[i] == "-set" && i + 2 < parts.len() {
                                        params.push(format!("{}={}", parts[i + 1], parts[i + 2]));
                                        i += 3;
                                    } else {
                                        i += 1;
                                    }
                                }
                            }
                            "async2sync" => passes.push(ScriptPass::Async2Sync),
                            "clk2fflogic" => passes.push(ScriptPass::Clk2FfLogic),
                            "cutpoint" => {
                                for &sig in &parts[1..] {
                                    if !sig.starts_with('-') {
                                        passes.push(ScriptPass::Cutpoint(sig.to_string()));
                                    }
                                }
                            }
                            "chformal" => {
                                if let Some(pass) = parse_chformal(&parts[1..]) {
                                    passes.push(pass);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "files" => {
                    for line in filter_section_lines(&expanded_lines, &tags) {
                        let line = line.trim();
                        if line.is_empty() {
                            continue;
                        }
                        let candidate = PathBuf::from(line);
                        let resolved = if candidate.is_absolute() {
                            candidate
                        } else {
                            base_dir.join(candidate)
                        };
                        // Header files (.vh/.svh/.h) are included via `include; add their dir to include_dirs only.
                        if matches!(
                            resolved.extension().and_then(|e| e.to_str()),
                            Some("vh" | "svh" | "h")
                        ) {
                            if let Some(parent) = resolved.parent() {
                                let p = parent.to_path_buf();
                                if !include_dirs.contains(&p) {
                                    include_dirs.push(p);
                                }
                            }
                            continue;
                        }
                        files.push(resolved);
                    }
                }
                _ => {}
            }
        }

        if engines.is_empty() {
            engines.push(SbyEngine::SmtBmc {
                solver: "z3".to_string(),
                unique: false,
            });
        }

        configs.push(SbyTaskConfig {
            name: task_name,
            mode,
            depth,
            skip,
            append,
            multiclock,
            expect,
            engines,
            passes,
            compile: CompileOptions {
                files,
                top,
                defines,
                include_dirs,
                params,
                formal_mode: true,
                frontend: vf_slang::Frontend::Auto,
            },
            inline_files,
        });
    }

    Ok(configs)
}

pub fn run_sby_task(cfg: &SbyTaskConfig, workdir: Option<&Path>) -> Result<SbyTaskResult> {
    let task_t0 = std::time::Instant::now();
    vf_ir::log::verbose(
        "sby",
        format_args!(
            "[{}] starting task (mode={:?}, depth={}, engines={:?}, files={})",
            cfg.name,
            cfg.mode,
            cfg.depth,
            cfg.engines,
            cfg.compile.files.len()
        ),
    );
    let mut compile = cfg.compile.clone();

    // Materialize `[file <name>]` inline files into a temp or workdir folder.
    let mut temp_inline_dir: Option<PathBuf> = None;
    if !cfg.inline_files.is_empty() {
        let dir = if let Some(wd) = workdir {
            let d = wd.join("src");
            fs::create_dir_all(&d)?;
            d
        } else {
            let pid = std::process::id();
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let d = std::env::temp_dir().join(format!("veloformal_sby_{}_{pid}_{ts}", cfg.name));
            fs::create_dir_all(&d)?;
            temp_inline_dir = Some(d.clone());
            d
        };
        compile.include_dirs.push(dir.clone());
        let mut inline_srcs = Vec::new();
        let mut sorted_inline: Vec<(&String, &String)> = cfg.inline_files.iter().collect();
        sorted_inline.sort_by_key(|(k, _)| *k);
        for (fname, content) in sorted_inline {
            let fp = dir.join(fname);
            if let Some(parent) = fp.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&fp, content)?;
            if fname.ends_with(".v") || fname.ends_with(".sv") {
                inline_srcs.push(fp);
            }
        }
        // Prepend inline files (e.g. `defines.sv`) so their `define directives apply across all sources.
        inline_srcs.extend(compile.files);
        compile.files = inline_srcs;
    }

    if compile.files.is_empty() {
        if let Some(d) = temp_inline_dir {
            let _ = fs::remove_dir_all(d);
        }
        bail!("task '{}': no Verilog/SV source files specified", cfg.name);
    }

    let mut module = compile_to_ir(&compile)?;
    if let Some(d) = temp_inline_dir {
        let _ = fs::remove_dir_all(d);
    }

    // Apply requested script passes (`chformal`, `async2sync`, `clk2fflogic`, `cutpoint`).
    let mut applied_clk2ff = false;
    for pass in &cfg.passes {
        match pass {
            ScriptPass::Chformal {
                filters,
                prefix,
                action,
            } => vf_ir::passes::chformal_multi(&mut module, filters, prefix.as_deref(), *action),
            ScriptPass::Async2Sync => async2sync(&mut module),
            ScriptPass::Clk2FfLogic => {
                clk2fflogic(&mut module);
                applied_clk2ff = true;
            }
            ScriptPass::Cutpoint(sig) => {
                vf_ir::passes::apply_cutpoint(&mut module, sig);
            }
        }
    }
    if (cfg.multiclock || has_multiple_clocks(&module)) && !applied_clk2ff {
        clk2fflogic(&mut module);
    } else if !applied_clk2ff {
        sync_single_clock_props(&mut module);
    }
    // Automatically run `async2sync` if any FF has an async reset so synchronous engines see it immediately.
    if module.ffs.iter().any(|f| f.async_reset.is_some()) {
        async2sync(&mut module);
    }

    let mut vcd_files = Vec::new();
    let (status, detail, traces): (String, String, Vec<(String, Vec<vf_smt::solver::TraceFrame>)>) =
        match cfg.mode {
            SbyMode::Bmc => {
                let solver = first_smt_solver(&cfg.engines);
                match run_bmc(
                    &module,
                    &BmcConfig {
                        depth: cfg.depth,
                        solver,
                        skip: cfg.skip,
                        append: cfg.append,
                    },
                )? {
                    BmcOutcome::Pass { depth } => {
                        ("PASS".into(), format!("BMC passed depth {depth}"), vec![])
                    }
                    BmcOutcome::Fail {
                        property,
                        step,
                        trace,
                    } => (
                        "FAIL".into(),
                        format!("assertion `{property}` violated at cycle {step}"),
                        vec![("trace.vcd".into(), trace)],
                    ),
                    BmcOutcome::AssumptionsUnsat { step } => (
                        "FAIL".into(),
                        format!("assumptions unsatisfiable at cycle {step}"),
                        vec![],
                    ),
                    BmcOutcome::Unknown { step } => {
                        ("UNKNOWN".into(), format!("solver unknown at cycle {step}"), vec![])
                    }
                }
            }
            SbyMode::Prove => {
                let outcome = run_prove_portfolio(&module, cfg)?;
                match outcome {
                    ProveOutcome::Proved { k } => {
                        let via = if cfg.engines.contains(&SbyEngine::AbcPdr) && k == 0 {
                            "PROVED (unbounded)".to_string()
                        } else {
                            format!("PROVED (unbounded, k={k})")
                        };
                        ("PASS".into(), via, vec![])
                    }
                    ProveOutcome::Fail {
                        property,
                        step,
                        trace,
                    } => (
                        "FAIL".into(),
                        format!("assertion `{property}` violated at cycle {step}"),
                        vec![("trace.vcd".into(), trace)],
                    ),
                    ProveOutcome::AssumptionsUnsat { step } => (
                        "FAIL".into(),
                        format!("assumptions unsatisfiable at cycle {step}"),
                        vec![],
                    ),
                    ProveOutcome::Unknown { max_k } => (
                        "UNKNOWN".into(),
                        format!("undecided up to k={max_k}"),
                        vec![],
                    ),
                }
            }
            SbyMode::Cover => {
                let solver = first_smt_solver(&cfg.engines);
                let results = run_cover(
                    &module,
                    &CoverConfig {
                        depth: cfg.depth,
                        solver,
                        append: cfg.append,
                    },
                )?;
                let mut all_ok = true;
                let mut out_traces = Vec::new();
                let mut msgs = Vec::new();
                for (i, r) in results.iter().enumerate() {
                    if let Some((step, tr)) = &r.reached {
                        msgs.push(format!("`{}`@{} ", r.name, step));
                        out_traces.push((format!("trace{i}.vcd"), tr.clone()));
                    } else {
                        msgs.push(format!("UNREACHED `{}` ", r.name));
                        all_ok = false;
                    }
                }
                (
                    if all_ok { "PASS" } else { "FAIL" }.into(),
                    msgs.join("; "),
                    out_traces,
                )
            }
            SbyMode::Live => {
                let solver = first_smt_solver(&cfg.engines);
                match vf_engine::live::run_live_with_engine(
                    &module,
                    &LiveConfig {
                        depth: cfg.depth,
                        solver,
                    },
                    "auto",
                )? {
                    LiveOutcome::Proved { engine, k } => (
                        "PASS".into(),
                        format!("liveness unboundedly PROVED ({engine}, k={k})"),
                        vec![],
                    ),
                    LiveOutcome::Pass { depth } => (
                        "UNKNOWN".into(),
                        format!("no fair starving lasso up to bounded depth {depth} (unbounded proof inconclusive)"),
                        vec![],
                    ),
                    LiveOutcome::Fail {
                        property,
                        loop_start,
                        loop_end,
                        trace,
                    } => (
                        "FAIL".into(),
                        format!(
                            "liveness `{property}` starved on fair lasso [{loop_start}..{loop_end}]"
                        ),
                        vec![("trace.vcd".into(), trace)],
                    ),
                    LiveOutcome::Unknown { step } => {
                        ("UNKNOWN".into(), format!("solver unknown at step {step}"), vec![])
                    }
                }
            }
        };

    // Write SBY-compatible workdir artifacts if requested (`status` + `engine_0/*.vcd`).
    if let Some(wd) = workdir {
        fs::create_dir_all(wd)?;
        fs::write(wd.join("status"), format!("{status}\n"))?;
        if !traces.is_empty() {
            let eng_dir = wd.join("engine_0");
            fs::create_dir_all(&eng_dir)?;
            for (fname, trace) in &traces {
                let p = eng_dir.join(fname);
                fs::write(&p, vcd::write_vcd(&module, trace))?;
                vcd_files.push(p);
            }
        }
    }

    let expected_ok = cfg.expect.contains(&status);
    vf_ir::log::verbose(
        "sby",
        format_args!(
            "[{}] finished: {} — {} ({:.1} ms)",
            cfg.name,
            status,
            detail,
            task_t0.elapsed().as_secs_f64() * 1000.0
        ),
    );
    Ok(SbyTaskResult {
        task: cfg.name.clone(),
        status,
        expected_ok,
        detail,
        vcd_files,
    })
}

/// Run all configured prove engines (k-induction and/or ABC PDR) concurrently; first
/// definitive `Proved` or `Fail` wins (SymbiYosys portfolio behavior).
fn run_prove_portfolio(module: &Module, cfg: &SbyTaskConfig) -> Result<ProveOutcome> {
    if cfg.engines.len() == 1 {
        return match &cfg.engines[0] {
            SbyEngine::SmtBmc { solver, unique } => {
                let pcfg = ProveConfig {
                    max_k: cfg.depth,
                    solver: solver.clone(),
                };
                if *unique {
                    vf_engine::kind::run_kinduction_unique(module, &pcfg)
                } else {
                    run_kinduction(module, &pcfg)
                }
            }
            SbyEngine::AbcPdr => run_pdr(module, &PdrConfig::default()),
            SbyEngine::Btor { solver } => vf_engine::btor_engine::run_btor(
                module,
                &vf_engine::btor_engine::BtorConfig {
                    solver: *solver,
                    depth: cfg.depth,
                    ..Default::default()
                },
            ),
        };
    }

    let cancel = vf_smt::solver::CancelToken::new();
    let (tx, rx) = mpsc::channel::<Result<ProveOutcome>>();
    let mut handles = Vec::new();
    for eng in &cfg.engines {
        let m_clone = module.clone();
        let eng_clone = eng.clone();
        let depth = cfg.depth;
        let tx_clone = tx.clone();
        let cancel_clone = std::sync::Arc::clone(&cancel);
        handles.push(thread::spawn(move || {
            let res = match eng_clone {
                SbyEngine::SmtBmc { solver, unique } => {
                    let pcfg = ProveConfig {
                        max_k: depth,
                        solver,
                    };
                    if unique {
                        vf_engine::kind::run_kinduction_unique(&m_clone, &pcfg)
                    } else {
                        vf_engine::kind::run_kinduction_cancellable(
                            &m_clone,
                            &pcfg,
                            Some(cancel_clone),
                        )
                    }
                }
                SbyEngine::AbcPdr => vf_engine::pdr::run_pdr_cancellable(
                    &m_clone,
                    &PdrConfig::default(),
                    Some(cancel_clone),
                ),
                SbyEngine::Btor { solver } => vf_engine::btor_engine::run_btor_cancellable(
                    &m_clone,
                    &vf_engine::btor_engine::BtorConfig {
                        solver,
                        depth,
                        ..Default::default()
                    },
                    Some(cancel_clone),
                ),
            };
            let _ = tx_clone.send(res);
        }));
    }
    drop(tx);

    let mut fallback: Option<ProveOutcome> = None;
    for res in rx {
        match res {
            Ok(out @ (ProveOutcome::Proved { .. } | ProveOutcome::Fail { .. })) => {
                cancel.cancel();
                for h in handles {
                    let _ = h.join();
                }
                return Ok(out);
            }
            Ok(other) => {
                fallback = Some(other);
            }
            Err(_) => {}
        }
    }
    for h in handles {
        let _ = h.join();
    }
    Ok(fallback.unwrap_or(ProveOutcome::Unknown { max_k: cfg.depth }))
}

fn first_smt_solver(engines: &[SbyEngine]) -> String {
    for e in engines {
        if let SbyEngine::SmtBmc { solver, .. } = e {
            return solver.clone();
        }
    }
    "z3".to_string()
}

fn strip_comment(line: &str) -> &str {
    line.split('#').next().unwrap_or("").trim()
}

fn tags_match_prefix(prefix: &str, tags: &HashSet<String>) -> bool {
    prefix.split_whitespace().any(|tok| {
        if let Some(neg_tok) = tok.strip_prefix('~') {
            !tags.contains(neg_tok)
        } else {
            tags.contains(tok)
        }
    })
}

fn is_valid_tag_prefix(p: &str) -> bool {
    !p.is_empty()
        && !p.contains('/')
        && !p.contains('\\')
        && p.split_whitespace()
            .all(|t| t.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '~' || c == '-'))
}

/// Filter lines in an `.sby` section, supporting both single-line `tag: body`
/// prefixes and multi-line `tag:` ... `--` blocks (SymbiYosys syntax).
fn filter_section_lines<'a>(lines: &'a [String], tags: &HashSet<String>) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut block_active: Option<bool> = None;

    for raw in lines {
        let line = strip_comment(raw);
        if line.is_empty() {
            continue;
        }
        if line == "--" {
            block_active = None;
            continue;
        }
        if let Some((prefix, rest)) = line.split_once(':') {
            let p = prefix.trim();
            let r = rest.trim();
            // Do NOT misparse Windows drive letters (`C:\path\file.sv` or `C:/path/file.sv`) as SBY task tags!
            let is_win_drive = p.len() == 1
                && p.as_bytes()[0].is_ascii_alphabetic()
                && (rest.starts_with('\\') || rest.starts_with('/'));
            if !is_win_drive
                && is_valid_tag_prefix(p)
                && (!tags.is_empty() || p.starts_with('~'))
            {
                let matched = tags_match_prefix(p, tags);
                if r.is_empty() {
                    // Start of multi-line tag block (`tag:` ... `--`)
                    block_active = Some(matched);
                } else if matched && block_active.unwrap_or(true) {
                    out.push(r);
                }
                continue;
            }
        }
        if block_active.unwrap_or(true) {
            out.push(line);
        }
    }
    out
}

fn parse_chformal(args: &[&str]) -> Option<ScriptPass> {
    let mut filters = Vec::new();
    let mut prefix = None;
    let mut action = None;
    for &a in args {
        match a {
            "-assert" => filters.push(PropertyKind::Assert),
            "-assume" => filters.push(PropertyKind::Assume),
            "-cover" => filters.push(PropertyKind::Cover),
            "-live" => filters.push(PropertyKind::Live),
            "-fair" => filters.push(PropertyKind::Fair),
            "-remove" => action = Some(ChformalAction::Remove),
            "-assert2assume" => action = Some(ChformalAction::Assert2Assume),
            "-assume2assert" => action = Some(ChformalAction::Assume2Assert),
            "-cover2assert" => action = Some(ChformalAction::Cover2Assert),
            "-live2fair" => action = Some(ChformalAction::Live2Fair),
            "-fair2live" => action = Some(ChformalAction::Fair2Live),
            other if !other.starts_with('-') => {
                prefix = Some(other.trim_start_matches("top/").to_string());
            }
            _ => {}
        }
    }
    action.map(|a| ScriptPass::Chformal {
        filters,
        prefix,
        action: a,
    })
}

/// Evaluate SymbiYosys `--pycode-begin--` ... `--pycode-end--` blocks per task.
/// Uses `python3` / `python` / `py -3` when installed, with a pure-Rust fallback evaluator for
/// common `output(...)` / `if "..." in tags:` blocks so `.sby` files work even without Python.
fn expand_pycode_blocks(
    lines: &[String],
    task_name: &str,
    tags: &HashSet<String>,
) -> Result<Vec<String>> {
    if !lines.iter().any(|l| l.trim() == "--pycode-begin--") {
        return Ok(lines.to_vec());
    }
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim() == "--pycode-begin--" {
            i += 1;
            let mut code = String::new();
            while i < lines.len() && lines[i].trim() != "--pycode-end--" {
                code.push_str(&lines[i]);
                code.push('\n');
                i += 1;
            }
            if i < lines.len() && lines[i].trim() == "--pycode-end--" {
                i += 1;
            }
            let emitted = run_sby_pycode(&code, task_name, tags)?;
            out.extend(emitted);
        } else {
            out.push(lines[i].clone());
            i += 1;
        }
    }
    Ok(out)
}

fn run_sby_pycode(code: &str, task_name: &str, tags: &HashSet<String>) -> Result<Vec<String>> {
    let mut sorted_tags: Vec<&str> = tags.iter().map(|s| s.as_str()).collect();
    sorted_tags.sort_unstable();
    let tags_json = serde_json::to_string(&sorted_tags)?;
    let task_json = serde_json::to_string(task_name)?;
    let wrapper = format!(
        "import json, sys\n\
         _out = []\n\
         def output(s): _out.append(str(s))\n\
         tags = set(json.loads({tags_json:?}))\n\
         task = json.loads({task_json:?})\n\
         exec(sys.stdin.read(), {{'tags': tags, 'task': task, 'output': output}})\n\
         sys.stdout.write('\\n'.join(_out))\n"
    );

    let candidates: &[(&str, &[&str])] = &[
        ("python3", &["-c"]),
        ("python", &["-c"]),
        ("py", &["-3", "-c"]),
    ];
    for (bin, pre_args) in candidates {
        if let Ok(mut child) = std::process::Command::new(bin)
            .args(*pre_args)
            .arg(&wrapper)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                use std::io::Write;
                let _ = stdin.write_all(code.as_bytes());
            }
            if let Ok(output) = child.wait_with_output() {
                if output.status.success() {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    return Ok(stdout.lines().map(|l| l.to_string()).collect());
                }
            }
        }
    }

    // Pure-Rust fallback for standard SBY pycode idioms when Python is not on PATH:
    // supports `if "<tag>" in tags:` / `elif ...:` / `else:` and `output("...")` / `output(f"...")`.
    let mut out = Vec::new();
    let mut active_indent: Option<usize> = None;
    let mut branch_active = true;
    let mut branch_taken = false;
    for raw in code.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        if let Some(ai) = active_indent {
            if indent <= ai && !trimmed.starts_with("elif ") && !trimmed.starts_with("else:") {
                active_indent = None;
                branch_active = true;
                branch_taken = false;
            }
        }
        if let Some(cond_s) = trimmed.strip_prefix("if ").and_then(|s| s.strip_suffix(':')) {
            active_indent = Some(indent);
            branch_active = eval_simple_py_cond(cond_s, task_name, tags);
            branch_taken = branch_active;
            continue;
        }
        if let Some(cond_s) = trimmed.strip_prefix("elif ").and_then(|s| s.strip_suffix(':')) {
            if branch_taken {
                branch_active = false;
            } else {
                branch_active = eval_simple_py_cond(cond_s, task_name, tags);
                branch_taken = branch_active;
            }
            continue;
        }
        if trimmed == "else:" {
            branch_active = !branch_taken;
            branch_taken = true;
            continue;
        }
        if !branch_active {
            continue;
        }
        if let Some(inner) = trimmed
            .strip_prefix("output(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let mut s = inner.trim();
            let is_fstr = s.starts_with("f\"") || s.starts_with("f'");
            if is_fstr {
                s = &s[1..];
            }
            let unquoted = s
                .strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .or_else(|| s.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
                .unwrap_or(s);
            let rendered = if is_fstr {
                unquoted.replace("{task}", task_name)
            } else {
                unquoted.to_string()
            };
            out.push(rendered);
        }
    }
    Ok(out)
}

fn eval_simple_py_cond(cond: &str, task_name: &str, tags: &HashSet<String>) -> bool {
    let c = cond.trim();
    if let Some((a, b)) = c.split_once(" and ") {
        return eval_simple_py_cond(a, task_name, tags) && eval_simple_py_cond(b, task_name, tags);
    }
    if let Some((a, b)) = c.split_once(" or ") {
        return eval_simple_py_cond(a, task_name, tags) || eval_simple_py_cond(b, task_name, tags);
    }
    if let Some(rest) = c.strip_prefix("not ") {
        return !eval_simple_py_cond(rest, task_name, tags);
    }
    if let Some((lhs, rhs)) = c.split_once(" not in ") {
        if rhs.trim() == "tags" {
            let tok = lhs.trim().trim_matches(&['"', '\''][..]);
            return !tags.contains(tok);
        }
    }
    if let Some((lhs, rhs)) = c.split_once(" in ") {
        if rhs.trim() == "tags" {
            let tok = lhs.trim().trim_matches(&['"', '\''][..]);
            return tags.contains(tok);
        }
    }
    if let Some((lhs, rhs)) = c.split_once("==") {
        if lhs.trim() == "task" {
            return rhs.trim().trim_matches(&['"', '\''][..]) == task_name;
        }
    }
    false
}
