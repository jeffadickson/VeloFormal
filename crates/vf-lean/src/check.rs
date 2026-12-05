use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use vf_engine::cache::content_hash_hex;
use vf_engine::cert::{LeanWitness, ProofCertificate};
use vf_ir::Module;

#[derive(Debug, Clone)]
pub struct LeanCheckConfig {
    pub lake_dir: PathBuf,
    pub allow_bv_decide: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AxiomAuditResult {
    pub theorem: String,
    pub axioms: Vec<String>,
    pub valid: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeanCheckReport {
    pub lean_version: String,
    pub theorems_checked: Vec<AxiomAuditResult>,
    pub all_passed: bool,
    pub allow_bv_decide: bool,
    pub raw_output: String,
}

const STANDARD_KERNEL_AXIOMS: &[&str] = &["propext", "Classical.choice", "Quot.sound"];
const COMPILER_AXIOMS: &[&str] = &["Lean.ofReduceBool", "Lean.trustCompiler"];

pub(crate) fn find_elan_tool(tool: &str) -> PathBuf {
    let candidates: Vec<PathBuf> = if cfg!(windows) {
        let mut v = Vec::new();
        if let Ok(home) = std::env::var("USERPROFILE") {
            v.push(PathBuf::from(home).join(".elan").join("bin").join(format!("{tool}.exe")));
        }
        v.push(PathBuf::from(format!("{tool}.exe")));
        v
    } else {
        let mut v = Vec::new();
        if let Ok(home) = std::env::var("HOME") {
            v.push(PathBuf::from(home).join(".elan").join("bin").join(tool));
        }
        v.push(PathBuf::from(tool));
        v
    };
    for c in &candidates {
        if c.is_file() {
            return c.clone();
        }
    }
    PathBuf::from(tool)
}

fn validate_axioms(theorem: &str, axioms: &[String], allow_bv_decide: bool) -> AxiomAuditResult {
    for ax in axioms {
        if ax == "sorryAx" {
            return AxiomAuditResult {
                theorem: theorem.to_string(),
                axioms: axioms.to_vec(),
                valid: false,
                reason: Some("theorem depends on `sorryAx` (incomplete proof)".into()),
            };
        }
        if COMPILER_AXIOMS.contains(&ax.as_str()) {
            if !allow_bv_decide {
                return AxiomAuditResult {
                    theorem: theorem.to_string(),
                    axioms: axioms.to_vec(),
                    valid: false,
                    reason: Some(format!(
                        "theorem depends on compiler trust axiom `{ax}` (pass --allow-bv-decide to accept)"
                    )),
                };
            }
            continue;
        }
        if !STANDARD_KERNEL_AXIOMS.contains(&ax.as_str()) {
            return AxiomAuditResult {
                theorem: theorem.to_string(),
                axioms: axioms.to_vec(),
                valid: false,
                reason: Some(format!("theorem depends on non-standard/custom axiom `{ax}`")),
            };
        }
    }
    AxiomAuditResult {
        theorem: theorem.to_string(),
        axioms: axioms.to_vec(),
        valid: true,
        reason: None,
    }
}

/// Parse `#print axioms` lines emitted by Lean 4 and enforce pure-kernel axiom discipline.
pub fn parse_print_axioms_output(
    stdout: &str,
    expected_theorems: &[String],
    allow_bv_decide: bool,
) -> Result<Vec<AxiomAuditResult>> {
    let mut parsed: Vec<AxiomAuditResult> = Vec::new();
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if !line.starts_with('\'') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('\'') {
            if let Some((thm, after_quote)) = rest.split_once('\'') {
                let tail = after_quote.trim();
                if tail.starts_with("does not depend on any axioms") {
                    parsed.push(validate_axioms(thm, &[], allow_bv_decide));
                } else if let Some(list_part) = tail.strip_prefix("depends on axioms:") {
                    let inner = list_part
                        .trim()
                        .trim_start_matches('[')
                        .trim_end_matches(']');
                    let axioms: Vec<String> = inner
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    parsed.push(validate_axioms(thm, &axioms, allow_bv_decide));
                }
            }
        }
    }

    for exp in expected_theorems {
        if !parsed.iter().any(|r| r.theorem == *exp) {
            parsed.push(AxiomAuditResult {
                theorem: exp.clone(),
                axioms: Vec::new(),
                valid: false,
                reason: Some(format!("missing `#print axioms` output for theorem `{exp}`")),
            });
        }
    }
    Ok(parsed)
}

/// Run `lake env lean` on a generated harness verifying every bound theorem and its axioms.
pub fn check_lean_theorems(
    theorems: &[String],
    imports: &[String],
    cfg: &LeanCheckConfig,
) -> Result<LeanCheckReport> {
    if theorems.is_empty() {
        bail!("no Lean theorems specified for checking");
    }
    let lake_exe = find_elan_tool("lake");
    let lean_exe = find_elan_tool("lean");

    let lean_version = Command::new(&lean_exe)
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.lines().next().unwrap_or("").trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into());

    let mut harness = String::new();
    for imp in imports {
        harness.push_str(&format!("import {imp}\n"));
    }
    harness.push('\n');
    for thm in theorems {
        harness.push_str(&format!("#check @{thm}\n"));
        harness.push_str(&format!("#print axioms {thm}\n"));
    }

    let check_path = cfg
        .lake_dir
        .join(format!(".vf_lean_check_{}.lean", std::process::id()));
    fs::write(&check_path, &harness)
        .with_context(|| format!("failed to write temporary harness {}", check_path.display()))?;

    let output = Command::new(&lake_exe)
        .arg("env")
        .arg("lean")
        .arg(&check_path)
        .current_dir(&cfg.lake_dir)
        .output();
    let _ = fs::remove_file(&check_path);

    let output = output.with_context(|| {
        format!(
            "failed to invoke `{}` in {}",
            lake_exe.display(),
            cfg.lake_dir.display()
        )
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let combined = format!("{stdout}\n{stderr}");

    if !output.status.success() {
        bail!(
            "Lean theorem check failed (exit {:?}):\n{}",
            output.status.code(),
            combined.trim()
        );
    }

    let audited = parse_print_axioms_output(&stdout, theorems, cfg.allow_bv_decide)?;
    let all_passed = !audited.is_empty() && audited.iter().all(|r| r.valid);

    Ok(LeanCheckReport {
        lean_version,
        theorems_checked: audited,
        all_passed,
        allow_bv_decide: cfg.allow_bv_decide,
        raw_output: combined,
    })
}

pub fn build_lean_certificate(
    contract_name: &str,
    raw_module: &Module,
    spec_source: &str,
    lean_module: &str,
    theorem_summary: &str,
    report: &LeanCheckReport,
    source_file_bytes: Option<&[u8]>,
) -> Result<ProofCertificate> {
    if !report.all_passed {
        let errs: Vec<String> = report
            .theorems_checked
            .iter()
            .filter(|r| !r.valid)
            .map(|r| {
                format!(
                    "{}: {}",
                    r.theorem,
                    r.reason.clone().unwrap_or_else(|| "invalid".into())
                )
            })
            .collect();
        bail!(
            "cannot emit ProofCertificate: Lean axiom audit failed ({})",
            errs.join("; ")
        );
    }
    let mut union_axioms: Vec<String> = Vec::new();
    for r in &report.theorems_checked {
        for ax in &r.axioms {
            if !union_axioms.contains(ax) {
                union_axioms.push(ax.clone());
            }
        }
    }
    union_axioms.sort();

    let file_sha256 = source_file_bytes
        .map(content_hash_hex)
        .unwrap_or_else(|| content_hash_hex(spec_source.as_bytes()));

    let lw = LeanWitness {
        theorem: theorem_summary.to_string(),
        module: lean_module.to_string(),
        lean_version: report.lean_version.clone(),
        file_sha256,
        axioms: union_axioms,
        allow_bv_decide: report.allow_bv_decide,
    };

    Ok(ProofCertificate::create_with_lean_witness(
        contract_name,
        raw_module,
        spec_source,
        "lean4",
        lw,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axiom_audit_enforces_kernel_only_unless_bv_decide_allowed() {
        let sample = "\
'CDCForge.ok_none' does not depend on any axioms
'CDCForge.ok_std' depends on axioms: [propext, Classical.choice, Quot.sound]
'CDCForge.bad_sorry' depends on axioms: [propext, sorryAx]
'CDCForge.bv_thm' depends on axioms: [propext, Lean.ofReduceBool, Lean.trustCompiler]
'CDCForge.custom_ax' depends on axioms: [propext, MyCustomAxiom]
";
        let expected = vec![
            "CDCForge.ok_none".to_string(),
            "CDCForge.ok_std".to_string(),
            "CDCForge.bad_sorry".to_string(),
            "CDCForge.bv_thm".to_string(),
            "CDCForge.custom_ax".to_string(),
        ];

        let strict = parse_print_axioms_output(sample, &expected, false).unwrap();
        assert!(strict[0].valid);
        assert!(strict[1].valid);
        assert!(!strict[2].valid, "sorryAx must always fail");
        assert!(!strict[3].valid, "Lean.ofReduceBool must fail when allow_bv_decide=false");
        assert!(!strict[4].valid, "custom axioms must always fail");

        let relaxed = parse_print_axioms_output(sample, &expected, true).unwrap();
        assert!(relaxed[0].valid);
        assert!(relaxed[1].valid);
        assert!(!relaxed[2].valid, "sorryAx must STILL fail even when allow_bv_decide=true");
        assert!(relaxed[3].valid, "bv_decide axioms allowed when flag is set");
        assert!(!relaxed[4].valid, "custom axioms must STILL fail when allow_bv_decide=true");
    }
}
