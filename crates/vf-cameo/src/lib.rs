//! `vf-cameo` — Cameo.Formal Frontend for VeloFormal.
//!
//! Supports both:
//! - Canonical `cameo.ast.v1` JSON AST (emitted by `cameo ast --no-check <file.cameo>`)
//! - Native pure-Rust `.cameo` parsing (zero external runtime dependency fallback)
//! - Transparent dual-format loading (`.cameo`, `.cameo.ast.json`, and `.vfc`)
//! - Lossless `.vfc` -> `.cameo` migration via [`emit_cameo`]

pub mod ast_json;
pub mod emit_cameo;
pub mod native_parser;

use anyhow::Result;
use std::fs;
use std::path::Path;
use std::process::Command;
use vf_dsl::ast::Contract;

pub use ast_json::parse_cameo_ast_json;
pub use emit_cameo::emit_cameo;
pub use native_parser::parse_cameo_native;

/// Parse a `.cameo` source file, preferring the official `cameo ast --no-check` JSON bridge
/// when `CAMEO_BIN` or `cameo` is available on `PATH` and falling back seamlessly to the
/// built-in pure-Rust Cameo.Formal parser.
pub fn parse_cameo_file(path: &Path) -> Result<Contract> {
    let text = fs::read_to_string(path)?;
    if text.trim_start().starts_with('{') {
        return parse_cameo_ast_json(&text);
    }

    // Try official `cameo ast --no-check` if configured or on PATH.
    let cameo_bin = std::env::var("CAMEO_BIN").unwrap_or_else(|_| "cameo".to_string());
    if let Ok(out) = Command::new(&cameo_bin)
        .args(["ast", "--no-check"])
        .arg(path)
        .output()
    {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Ok(contract) = parse_cameo_ast_json(&stdout) {
                return Ok(contract);
            }
        }
    }

    parse_cameo_native(&text)
}

/// Parse a specification file transparently: supports `.cameo`, `.json` (`cameo.ast.v1`),
/// and `.vfc` (kept alongside Cameo.Formal for side-by-side comparison).
pub fn parse_spec_file(path: &Path) -> Result<Contract> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "cameo" => parse_cameo_file(path),
        "json" => {
            let text = fs::read_to_string(path)?;
            parse_cameo_ast_json(&text)
        }
        _ => {
            let text = fs::read_to_string(path)?;
            parse_spec_str(&text, Some(path.to_string_lossy().as_ref()))
        }
    }
}

/// Parse a specification string transparently (auto-detecting `cameo.ast.v1` JSON,
/// Cameo.Formal `@contract` syntax, or `.vfc` syntax).
pub fn parse_spec_str(text: &str, hint_path: Option<&str>) -> Result<Contract> {
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') {
        return parse_cameo_ast_json(trimmed);
    }
    let is_cameo_ext = hint_path
        .map(|p| p.ends_with(".cameo"))
        .unwrap_or(false);
    if is_cameo_ext || text.contains("@contract") {
        parse_cameo_native(text)
    } else {
        vf_dsl::parse_contract(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_vfc_to_cameo_and_back() {
        let vfc = r#"
contract CounterSafety for counter_rtl {
    parameter MAX_VAL: int where MAX_VAL > 0;
    clock posedge clk;
    reset when rst;

    require bounded_enable: !enable || unsigned(count) < MAX_VAL;
    invariant bounded: unsigned(count) <= MAX_VAL;
    invariant holds_when_idle: !prev(enable) => stable(count);

    operation increment when enable {
        ensure advances after 1 cycles:
            count == at_trigger(count) + 1;
    }

    cover reaches_max: unsigned(count) == MAX_VAL;
}
"#;
        let orig = vf_dsl::parse_contract(vfc).expect("parse vfc");
        let cameo_src = emit_cameo(&orig);
        let reparsed = parse_cameo_native(&cameo_src).expect("parse emitted cameo");
        assert_eq!(orig.name, reparsed.name);
        assert_eq!(orig.target_module, reparsed.target_module);
        assert_eq!(orig.params.len(), reparsed.params.len());
        assert_eq!(orig.requires.len(), reparsed.requires.len());
        assert_eq!(orig.invariants.len(), reparsed.invariants.len());
        assert_eq!(orig.operations.len(), reparsed.operations.len());
        assert_eq!(orig.covers.len(), reparsed.covers.len());
    }

    #[test]
    fn pure_helper_fn_inlining_for_divider_spec() {
        let cameo = r#"
fn expected_quot(num, den) {
    return num / den
}

fn expected_rem(num, den) {
    return num % den
}

@contract(module = "divider_rtl", clock = "posedge clk", reset = "rst")
fn DividerSpec() {
    @require
    let nonzero_den = den != 0

    @invariant
    let quot_ok = done => quot == expected_quot(num, den)

    @invariant
    let rem_ok = done => rem == expected_rem(num, den)
}
"#;
        let c = parse_cameo_native(cameo).expect("parse divider cameo");
        assert_eq!(c.name, "DividerSpec");
        assert_eq!(c.target_module, "divider_rtl");
        assert_eq!(c.requires.len(), 1);
        assert_eq!(c.invariants.len(), 2);
    }

    #[test]
    fn lean_proof_binding_roundtrips_vfc_cameo_and_ast_json() {
        let vfc = r#"
contract PulseSafety for cdcforge_pulse_sync {
    clock posedge dst_clk;
    reset when !dst_rst_n;

    invariant pulse_out_ok: dst_pulse == 0 || dst_pulse == 1;
    lean pulse_cons for pulse_out_ok: "CDCForge.pulse_conservation";
    lean no_spurious: "CDCForge.no_spurious_dst_pulse";
}
"#;
        let orig = vf_dsl::parse_contract(vfc).expect("parse vfc with lean clauses");
        assert_eq!(orig.lean_proofs.len(), 2);
        assert_eq!(orig.lean_proofs[0].label, "pulse_cons");
        assert_eq!(orig.lean_proofs[0].prop_ref.as_deref(), Some("pulse_out_ok"));
        assert_eq!(orig.lean_proofs[0].theorem, "CDCForge.pulse_conservation");

        let cameo_src = emit_cameo(&orig);
        assert!(cameo_src.contains("@lean("));
        let from_cameo = parse_cameo_native(&cameo_src).expect("reparse cameo");
        assert_eq!(from_cameo.lean_proofs.len(), 2);
        assert_eq!(from_cameo.lean_proofs[0].theorem, orig.lean_proofs[0].theorem);
        assert_eq!(from_cameo.lean_proofs[0].prop_ref, orig.lean_proofs[0].prop_ref);
        assert_eq!(from_cameo.lean_proofs[1].label, "no_spurious");

        let fmt_vfc = vf_dsl::fmt::format_contract(&from_cameo);
        let reparsed_vfc = vf_dsl::parse_contract(&fmt_vfc).expect("reparse formatted vfc");
        assert_eq!(reparsed_vfc.lean_proofs.len(), 2);
        assert_eq!(reparsed_vfc.lean_proofs[0].theorem, "CDCForge.pulse_conservation");

        // Stacked `@invariant @lean(...)` and `cameo.ast.v1` JSON form
        let ast_json = r#"{
            "schema": "cameo.ast.v1",
            "body": [
                {
                    "kind": "FunctionStat",
                    "name": "PulseSpec",
                    "attributes": [{"name": "contract", "args": [{"name": "module", "value": {"kind": "StringExpr", "value": "cdcforge_pulse_sync"}}]}],
                    "body": {
                        "body": [
                            {
                                "kind": "LocalStat",
                                "names": [{"name": "pulse_inv"}],
                                "values": [{"kind": "BoolExpr", "value": true}],
                                "attributes": [
                                    {"name": "invariant", "args": []},
                                    {"name": "lean", "args": [{"name": "theorem", "value": {"kind": "StringExpr", "value": "CDCForge.pulse_conservation"}}]}
                                ]
                            },
                            {
                                "kind": "LocalStat",
                                "names": [{"name": "extra_proof"}],
                                "values": [{"kind": "BoolExpr", "value": true}],
                                "attributes": [
                                    {"name": "lean", "args": [{"name": "theorem", "value": {"kind": "StringExpr", "value": "CDCForge.no_spurious_dst_pulse"}}, {"name": "prop", "value": {"kind": "StringExpr", "value": "pulse_inv"}}]}
                                ]
                            }
                        ]
                    }
                }
            ]
        }"#;
        let from_json = parse_cameo_ast_json(ast_json).expect("parse cameo.ast.v1 with @lean");
        assert_eq!(from_json.lean_proofs.len(), 2);
        assert_eq!(from_json.lean_proofs[0].theorem, "CDCForge.pulse_conservation");
        assert_eq!(from_json.lean_proofs[0].prop_ref.as_deref(), Some("pulse_inv"));
        assert_eq!(from_json.lean_proofs[1].label, "extra_proof");
        assert_eq!(from_json.lean_proofs[1].prop_ref.as_deref(), Some("pulse_inv"));
    }
}
