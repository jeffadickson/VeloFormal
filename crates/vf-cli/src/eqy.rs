use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use vf_engine::equiv::{check_slec, SlecConfig};
use vf_engine::kind::ProveOutcome;
use vf_ir::passes::insert_cutpoints;
use vf_slang::{compile_to_ir, CompileOptions};

#[derive(Debug, Clone)]
pub struct EqySide {
    pub files: Vec<PathBuf>,
    pub top: Option<String>,
    pub defines: Vec<String>,
    pub params: Vec<String>,
    pub include_dirs: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct EqyPartition {
    pub name: String,
    pub only_outputs: Vec<String>,
    pub cutpoints: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EqyProject {
    pub gold: EqySide,
    pub gate: EqySide,
    pub depth: usize,
    pub solver: String,
    pub engine: String,
    pub latency_gold: usize,
    pub latency_gate: usize,
    pub ignore_outputs: Vec<String>,
    pub valid_cond: Option<String>,
    pub global_cutpoints: Vec<String>,
    pub partitions: Vec<EqyPartition>,
}

#[derive(Debug, Clone)]
pub struct EqyPartitionResult {
    pub partition: String,
    pub outcome: ProveOutcome,
}

/// Parse a Yosys EQY (`.eqy`) equivalence-checking project file
/// (`[options]`, `[gold]`, `[gate]`, `[match ...]`, `[collect ...]`, `[partition ...]`, `[strategy ...]`).
pub fn parse_eqy_file(path: &Path) -> Result<EqyProject> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read EQY project '{}'", path.display()))?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));

    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut cur_sec: Option<String> = None;
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let name = trimmed[1..trimmed.len() - 1].trim().to_string();
            sections.push((name.clone(), Vec::new()));
            cur_sec = Some(name);
        } else if cur_sec.is_some() {
            sections.last_mut().unwrap().1.push(raw.to_string());
        }
    }

    let empty_side = || EqySide {
        files: Vec::new(),
        top: None,
        defines: Vec::new(),
        params: Vec::new(),
        include_dirs: vec![base_dir.to_path_buf()],
    };

    let mut proj = EqyProject {
        gold: empty_side(),
        gate: empty_side(),
        depth: 10,
        solver: "z3".to_string(),
        engine: "auto".to_string(),
        latency_gold: 0,
        latency_gate: 0,
        ignore_outputs: Vec::new(),
        valid_cond: None,
        global_cutpoints: Vec::new(),
        partitions: Vec::new(),
    };

    let parse_side = |side: &mut EqySide, lines: &[String]| {
        for raw in lines {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            match parts.first().copied() {
                Some("read" | "read_verilog") => {
                    let mut i = 1;
                    while i < parts.len() {
                        let tok = parts[i];
                        if (tok == "-D" || tok == "-define") && i + 1 < parts.len() {
                            side.defines.push(parts[i + 1].to_string());
                            i += 2;
                        } else if let Some(def) = tok.strip_prefix("-D") {
                            if !def.is_empty() {
                                side.defines.push(def.to_string());
                            }
                            i += 1;
                        } else if tok == "-I" && i + 1 < parts.len() {
                            side.include_dirs.push(base_dir.join(parts[i + 1]));
                            i += 2;
                        } else if tok.starts_with('-') {
                            i += 1;
                        } else {
                            let p = PathBuf::from(tok);
                            side.files.push(if p.is_absolute() { p } else { base_dir.join(p) });
                            i += 1;
                        }
                    }
                }
                Some("prep" | "hierarchy") => {
                    let mut i = 1;
                    while i < parts.len() {
                        if parts[i] == "-top" && i + 1 < parts.len() {
                            side.top = Some(parts[i + 1].to_string());
                            i += 2;
                        } else if parts[i] == "-chparam" && i + 2 < parts.len() {
                            side.params.push(format!("{}={}", parts[i + 1], parts[i + 2]));
                            i += 3;
                        } else {
                            i += 1;
                        }
                    }
                }
                _ => {}
            }
        }
    };

    for (sec, lines) in &sections {
        let sec_l = sec.to_ascii_lowercase();
        if sec_l == "gold" {
            parse_side(&mut proj.gold, lines);
        } else if sec_l == "gate" {
            parse_side(&mut proj.gate, lines);
        } else if sec_l == "options" {
            for raw in lines {
                let line = raw.split('#').next().unwrap_or("").trim();
                let parts: Vec<&str> = line.split_whitespace().collect();
                match parts.as_slice() {
                    ["depth", n] => proj.depth = n.parse().context("invalid .eqy depth")?,
                    ["solver", s] => proj.solver = (*s).to_string(),
                    ["engine", e] => proj.engine = (*e).to_string(),
                    ["latency_gold", n] => proj.latency_gold = n.parse().unwrap_or(0),
                    ["latency_gate", n] => proj.latency_gate = n.parse().unwrap_or(0),
                    ["ignore_output", o] => proj.ignore_outputs.push((*o).to_string()),
                    ["valid_cond", rest @ ..] => proj.valid_cond = Some(rest.join(" ")),
                    ["cutpoint", sig] => proj.global_cutpoints.push((*sig).to_string()),
                    _ => {}
                }
            }
        } else if sec_l.starts_with("strategy ") {
            for raw in lines {
                let line = raw.split('#').next().unwrap_or("").trim();
                let parts: Vec<&str> = line.split_whitespace().collect();
                match parts.first().copied() {
                    Some("use") => match parts.get(1).copied() {
                        Some("sat" | "sby") => proj.engine = "auto".to_string(),
                        Some("pdr") => proj.engine = "pdr".to_string(),
                        Some("kind" | "smt") => proj.engine = "kind".to_string(),
                        _ => {}
                    },
                    Some("depth") => {
                        if let Some(n) = parts.get(1).and_then(|s| s.parse().ok()) {
                            proj.depth = n;
                        }
                    }
                    _ => {}
                }
            }
        } else if sec_l.starts_with("match ") || sec_l.starts_with("collect ") {
            for raw in lines {
                let line = raw.split('#').next().unwrap_or("").trim();
                let parts: Vec<&str> = line.split_whitespace().collect();
                if let Some("cutpoint" | "gold-match") = parts.first().copied() {
                    if let Some(sig) = parts.get(1) {
                        proj.global_cutpoints.push((*sig).to_string());
                    }
                }
            }
        } else if let Some(pname) = sec.strip_prefix("partition ").or_else(|| sec.strip_prefix("PARTITION ")) {
            let mut part = EqyPartition {
                name: pname.trim().to_string(),
                only_outputs: Vec::new(),
                cutpoints: Vec::new(),
            };
            for raw in lines {
                let line = raw.split('#').next().unwrap_or("").trim();
                let parts: Vec<&str> = line.split_whitespace().collect();
                match parts.first().copied() {
                    Some("output" | "outputs" | "only") => {
                        for tok in &parts[1..] {
                            for o in tok.split(',') {
                                let t = o.trim();
                                if !t.is_empty() {
                                    part.only_outputs.push(t.to_string());
                                }
                            }
                        }
                    }
                    Some("cutpoint") => {
                        if let Some(sig) = parts.get(1) {
                            part.cutpoints.push((*sig).to_string());
                        }
                    }
                    _ => {}
                }
            }
            proj.partitions.push(part);
        }
    }

    if proj.gold.files.is_empty() || proj.gate.files.is_empty() {
        bail!(
            "EQY project '{}' must specify RTL files in both [gold] and [gate]",
            path.display()
        );
    }
    Ok(proj)
}

/// Run a Yosys EQY (`.eqy`) project, proving equivalence across all partitions (or the whole module).
pub fn run_eqy_file(path: &Path) -> Result<(EqyProject, Vec<EqyPartitionResult>)> {
    let proj = parse_eqy_file(path)?;

    let compile_side = |s: &EqySide| -> Result<vf_ir::Module> {
        let mut opts = CompileOptions::for_files(s.files.clone());
        opts.top = s.top.clone();
        opts.defines = s.defines.clone();
        opts.params = s.params.clone();
        opts.include_dirs = s.include_dirs.clone();
        compile_to_ir(&opts)
    };
    let mut gold = compile_side(&proj.gold)?;
    let mut gate = compile_side(&proj.gate)?;

    if !proj.global_cutpoints.is_empty() {
        insert_cutpoints(&mut gold, &proj.global_cutpoints);
        insert_cutpoints(&mut gate, &proj.global_cutpoints);
    }

    let partitions = if proj.partitions.is_empty() {
        vec![EqyPartition {
            name: "top".to_string(),
            only_outputs: Vec::new(),
            cutpoints: Vec::new(),
        }]
    } else {
        proj.partitions.clone()
    };

    let mut results = Vec::with_capacity(partitions.len());
    for part in partitions {
        let mut g_part = gold.clone();
        let mut t_part = gate.clone();
        if !part.cutpoints.is_empty() {
            insert_cutpoints(&mut g_part, &part.cutpoints);
            insert_cutpoints(&mut t_part, &part.cutpoints);
        }
        let cfg = SlecConfig {
            depth: proj.depth,
            solver: proj.solver.clone(),
            engine: proj.engine.clone(),
            latency_gold: proj.latency_gold,
            latency_gate: proj.latency_gate,
            ignore_outputs: proj.ignore_outputs.clone(),
            outputs: part.only_outputs.clone(),
            valid_cond: proj.valid_cond.clone(),
            ..Default::default()
        };
        let (_, outcome) = check_slec(&g_part, &t_part, &cfg)?;
        results.push(EqyPartitionResult {
            partition: part.name,
            outcome,
        });
    }

    Ok((proj, results))
}
