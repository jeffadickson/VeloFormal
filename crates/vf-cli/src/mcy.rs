use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use vf_dsl::{lower_contract_to_ir, ContractRole};
use vf_engine::coverage::{run_mutation_analysis, MutationConfig, MutationReport};
use vf_ir::passes::{async2sync, clk2fflogic, has_multiple_clocks, sync_single_clock_props};
use vf_slang::{compile_to_ir, CompileOptions};

#[derive(Debug, Clone)]
pub struct McyProject {
    pub size: usize,
    pub depth: usize,
    pub solver: String,
    pub top: Option<String>,
    pub files: Vec<PathBuf>,
    pub include_dirs: Vec<PathBuf>,
    pub defines: Vec<String>,
    pub params: Vec<String>,
    pub spec_file: Option<PathBuf>,
    pub categories: Vec<String>,
    pub check_equiv: bool,
    pub min_score: Option<f64>,
    pub db_path: Option<PathBuf>,
    pub sim_cmd: Option<String>,
}

/// Parse a Yosys MCY (`.mcy`) project file (`[options]`, `[script]`, `[files]`, `[test <name>]`).
pub fn parse_mcy_file(path: &Path) -> Result<McyProject> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read MCY project '{}'", path.display()))?;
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

    let mut proj = McyProject {
        size: 16,
        depth: 12,
        solver: "z3".to_string(),
        top: None,
        files: Vec::new(),
        include_dirs: vec![base_dir.to_path_buf()],
        defines: Vec::new(),
        params: Vec::new(),
        spec_file: None,
        categories: Vec::new(),
        check_equiv: true,
        min_score: None,
        db_path: None,
        sim_cmd: None,
    };

    for (sec, lines) in &sections {
        let sec_l = sec.to_ascii_lowercase();
        if sec_l == "options" {
            for raw in lines {
                let line = raw.split('#').next().unwrap_or("").trim();
                if line.is_empty() {
                    continue;
                }
                let parts: Vec<&str> = line.split_whitespace().collect();
                match parts.as_slice() {
                    ["size", n] | ["max_mutants", n] => {
                        proj.size = n.parse().context("invalid .mcy size")?;
                    }
                    ["depth", n] => {
                        proj.depth = n.parse().context("invalid .mcy depth")?;
                    }
                    ["solver", s] => proj.solver = (*s).to_string(),
                    ["spec", p] => proj.spec_file = Some(base_dir.join(p)),
                    ["db", p] => proj.db_path = Some(base_dir.join(p)),
                    ["equiv", "off" | "false"] => proj.check_equiv = false,
                    ["equiv", "on" | "true"] => proj.check_equiv = true,
                    ["min_score", n] => {
                        proj.min_score = Some(n.parse().context("invalid .mcy min_score")?);
                    }
                    ["categories", rest @ ..] => {
                        for tok in rest {
                            for c in tok.split(',') {
                                let t = c.trim();
                                if !t.is_empty() {
                                    proj.categories.push(t.to_string());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        } else if sec_l == "script" {
            for raw in lines {
                let line = raw.split('#').next().unwrap_or("").trim();
                if line.is_empty() {
                    continue;
                }
                let parts: Vec<&str> = line.split_whitespace().collect();
                match parts.first().copied() {
                    Some("prep" | "hierarchy") => {
                        let mut i = 1;
                        while i < parts.len() {
                            if parts[i] == "-top" && i + 1 < parts.len() {
                                proj.top = Some(parts[i + 1].to_string());
                                i += 2;
                            } else if parts[i] == "-chparam" && i + 2 < parts.len() {
                                proj.params.push(format!("{}={}", parts[i + 1], parts[i + 2]));
                                i += 3;
                            } else {
                                i += 1;
                            }
                        }
                    }
                    Some("read" | "read_verilog") => {
                        let mut i = 1;
                        while i < parts.len() {
                            if (parts[i] == "-D" || parts[i] == "-define") && i + 1 < parts.len() {
                                proj.defines.push(parts[i + 1].to_string());
                                i += 2;
                            } else if let Some(def) = parts[i].strip_prefix("-D") {
                                if !def.is_empty() {
                                    proj.defines.push(def.to_string());
                                }
                                i += 1;
                            } else {
                                i += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
        } else if sec_l == "files" {
            for raw in lines {
                let line = raw.split('#').next().unwrap_or("").trim();
                if line.is_empty() {
                    continue;
                }
                let p = PathBuf::from(line);
                let resolved = if p.is_absolute() {
                    p
                } else {
                    base_dir.join(p)
                };
                if matches!(
                    resolved.extension().and_then(|e| e.to_str()),
                    Some("vfc" | "cameo")
                ) {
                    proj.spec_file = Some(resolved);
                } else if matches!(
                    resolved.extension().and_then(|e| e.to_str()),
                    Some("vh" | "svh" | "h")
                ) {
                    if let Some(par) = resolved.parent() {
                        proj.include_dirs.push(par.to_path_buf());
                    }
                } else {
                    proj.files.push(resolved);
                }
            }
        } else if sec_l.starts_with("test ") {
            for raw in lines {
                let line = raw.split('#').next().unwrap_or("").trim();
                if let Some(cmd) = line.strip_prefix("run ") {
                    proj.sim_cmd = Some(cmd.trim().to_string());
                }
            }
        }
    }

    if proj.files.is_empty() {
        bail!("no RTL files found in [files] section of '{}'", path.display());
    }
    Ok(proj)
}

/// Execute a Yosys MCY (`.mcy`) project via VeloFormal's formal + hybrid mutation engine.
pub fn run_mcy_file(path: &Path) -> Result<(McyProject, MutationReport)> {
    let proj = parse_mcy_file(path)?;
    let mut opts = CompileOptions::for_files(proj.files.clone());
    opts.top = proj.top.clone();
    opts.defines = proj.defines.clone();
    opts.include_dirs = proj.include_dirs.clone();
    opts.params = proj.params.clone();
    let mut m = compile_to_ir(&opts)?;
    if has_multiple_clocks(&m) {
        clk2fflogic(&mut m);
    } else {
        sync_single_clock_props(&mut m);
    }
    if m.ffs.iter().any(|f| f.async_reset.is_some()) {
        async2sync(&mut m);
    }

    if let Some(ref sp) = proj.spec_file {
        let spec_src = fs::read_to_string(sp)
            .with_context(|| format!("failed to read spec '{}'", sp.display()))?;
        let contract = vf_cameo::parse_spec_str(&spec_src, Some(&sp.to_string_lossy()))?;
        let lowered = lower_contract_to_ir(&m, &contract, ContractRole::Provider, &HashMap::new())?;
        m = lowered.module;
    }

    let report = run_mutation_analysis(
        &m,
        &MutationConfig {
            depth: proj.depth,
            max_mutants: proj.size,
            solver: proj.solver.clone(),
            categories: proj.categories.clone(),
            check_equivalence: proj.check_equiv,
            reset_db: false,
            db_path: proj.db_path.clone(),
            sim_cmd: proj.sim_cmd.clone(),
        },
    )?;
    Ok((proj, report))
}
