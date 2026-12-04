//! Flagship CDCForge Verification Suite (`examples/42_cdcforge/`)
//!
//! Proves all 8 CDCForge SystemVerilog primitives with:
//!   1. Non-invasive `.vfc` contracts + vacuity + reachability covers (via `veloformal contract`)
//!   2. Lossless Cameo.Formal (`.vfc` <-> `.cameo`) round-trip verification
//!   3. Structural `veloformal cdc` checks (clean on CDCForge, catches bugs on `cdcforge_buggy_cdc`)
//!   4. 6-way FPGA vendor SLEC equivalence (2-stage XILINX/ACTEL/LATTICE/GOWIN + 3-stage RTG4/RTAX)
//!   5. 4-gate Anti-Cheating Trust Audit (`veloformal audit`)

use std::path::PathBuf;
use std::process::Command;

use vf_apps::cdc::{run_cdc_analysis, CdcConfig, CdcSeverity, GrayStatus};
use vf_cameo::{emit_cameo, parse_cameo_native};
use vf_dsl::parse_contract;
use vf_engine::equiv::{check_slec, SlecConfig};
use vf_engine::kind::ProveOutcome;
use vf_slang::{compile_to_ir, CompileOptions};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn cdcforge_root() -> PathBuf {
    repo_root().join("examples").join("42_cdcforge")
}

fn rtl(name: &str) -> PathBuf {
    cdcforge_root().join("rtl").join(name)
}

fn contract_path(name: &str) -> PathBuf {
    cdcforge_root().join("contracts").join(name)
}

fn verify_cdcforge_module(rtl_files: &[&str], top: &str, vfc_name: &str) {
    let vfc_file = contract_path(vfc_name);
    let vfc_src = std::fs::read_to_string(&vfc_file)
        .unwrap_or_else(|e| panic!("failed to read {vfc_name}: {e}"));

    // 1. Parse .vfc and verify lossless Cameo.Formal roundtrip
    let contract = parse_contract(&vfc_src)
        .unwrap_or_else(|e| panic!("failed to parse {vfc_name}: {e}"));
    let cameo_src = emit_cameo(&contract);
    let cameo_roundtrip = parse_cameo_native(&cameo_src)
        .unwrap_or_else(|e| panic!("Cameo.Formal roundtrip failed for {vfc_name}: {e}"));
    assert_eq!(
        contract.invariants.len(),
        cameo_roundtrip.invariants.len(),
        "Cameo.Formal invariant count mismatch for {vfc_name}"
    );
    assert_eq!(
        contract.covers.len(),
        cameo_roundtrip.covers.len(),
        "Cameo.Formal cover count mismatch for {vfc_name}"
    );

    // 2. Run `veloformal contract ... --vacuity` end-to-end
    let bin = env!("CARGO_BIN_EXE_veloformal");
    let mut cmd = Command::new(bin);
    cmd.current_dir(repo_root()).arg("contract");
    for f in rtl_files {
        cmd.arg(rtl(f));
    }
    cmd.arg("--spec")
        .arg(&vfc_file)
        .arg("--top")
        .arg(top)
        .arg("--vacuity");

    let out = cmd.output().expect("failed to run veloformal contract");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "veloformal contract failed for {top} ({vfc_name}):\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}"
    );
    assert!(
        stdout.contains("PROVED"),
        "expected PROVED for {top}:\n{stdout}"
    );
    assert!(
        !stdout.contains("VACUOUS\t") && !stdout.contains("\nVACUOUS "),
        "expected all properties NON-VACUOUS for {top}:\n{stdout}"
    );
    assert!(
        !stdout.contains("UNREACHED"),
        "expected all covers REACHED for {top}:\n{stdout}"
    );
}

#[test]
fn cdcforge_01_sync_ff_proves() {
    verify_cdcforge_module(
        &["cdcforge_sync_ff.sv"],
        "cdcforge_sync_ff",
        "cdcforge_sync_ff.vfc",
    );
}

#[test]
fn cdcforge_02_reset_sync_proves() {
    verify_cdcforge_module(
        &["cdcforge_sync_ff.sv", "cdcforge_reset_sync.sv"],
        "cdcforge_reset_sync",
        "cdcforge_reset_sync.vfc",
    );
}

#[test]
fn cdcforge_03_pulse_sync_proves() {
    verify_cdcforge_module(
        &["cdcforge_sync_ff.sv", "cdcforge_pulse_sync.sv"],
        "cdcforge_pulse_sync",
        "cdcforge_pulse_sync.vfc",
    );
}

#[test]
fn cdcforge_04_gray_sync_proves() {
    verify_cdcforge_module(
        &["cdcforge_sync_ff.sv", "cdcforge_gray_sync.sv"],
        "cdcforge_gray_sync",
        "cdcforge_gray_sync.vfc",
    );
}

#[test]
fn cdcforge_05_mcp_reg_proves() {
    verify_cdcforge_module(
        &["cdcforge_sync_ff.sv", "cdcforge_mcp_reg.sv"],
        "cdcforge_mcp_reg",
        "cdcforge_mcp_reg.vfc",
    );
}

#[test]
fn cdcforge_06_async_fifo_proves() {
    verify_cdcforge_module(
        &["cdcforge_sync_ff.sv", "cdcforge_async_fifo.sv"],
        "cdcforge_async_fifo",
        "cdcforge_async_fifo.vfc",
    );
}

#[test]
fn cdcforge_07_bus_mailbox_proves() {
    verify_cdcforge_module(
        &["cdcforge_sync_ff.sv", "cdcforge_bus_mailbox.sv"],
        "cdcforge_bus_mailbox",
        "cdcforge_bus_mailbox.vfc",
    );
}

#[test]
fn cdcforge_08_skid_buffer_proves() {
    verify_cdcforge_module(
        &["cdcforge_sync_ff.sv", "cdcforge_skid_buffer.sv"],
        "cdcforge_skid_buffer",
        "cdcforge_skid_buffer.vfc",
    );
}

#[test]
fn cdcforge_structural_cdc_clean_and_catches_buggy_cdc() {
    // 1. Clean CDCForge multi-clock modules have ZERO structural CDC errors
    //    and formally pass Gray-code verification on all multi-bit pointer/counter crossings.
    for (file, top, grays) in [
        ("cdcforge_pulse_sync.sv", "cdcforge_pulse_sync", vec![]),
        ("cdcforge_gray_sync.sv", "cdcforge_gray_sync", vec!["src_gray"]),
        ("cdcforge_async_fifo.sv", "cdcforge_async_fifo", vec!["wptr", "rptr"]),
        ("cdcforge_skid_buffer.sv", "cdcforge_skid_buffer", vec!["wptr", "rptr"]),
    ] {
        let mut copts = CompileOptions::for_files(vec![rtl("cdcforge_sync_ff.sv"), rtl(file)]);
        copts.top = Some(top.to_string());
        let raw = compile_to_ir(&copts).expect("compile");
        let cfg = CdcConfig {
            gray_signals: grays.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        let rep = run_cdc_analysis(&raw, &cfg).expect("cdc");
        let errs: Vec<_> = rep
            .findings
            .iter()
            .filter(|f| f.severity == CdcSeverity::Error)
            .collect();
        assert!(
            errs.is_empty(),
            "expected zero structural CDC errors on {top}, got {errs:?}"
        );
        for g in &grays {
            assert!(
                rep.gray_results
                    .iter()
                    .any(|r| r.signal == *g && matches!(r.status, GrayStatus::Proved)),
                "expected Gray-code check on {top}.{g} to be PROVED, got {:?}",
                rep.gray_results
            );
        }
    }

    // 2. Deliberately buggy CDC reference MUST trigger both multi_bit_cdc error and Gray failure
    let mut buggy_opts = CompileOptions::for_files(vec![rtl("cdcforge_buggy_cdc.sv")]);
    buggy_opts.top = Some("cdcforge_buggy_cdc".to_string());
    let buggy_raw = compile_to_ir(&buggy_opts).expect("compile buggy");
    let buggy_rep = run_cdc_analysis(
        &buggy_raw,
        &CdcConfig {
            gray_signals: vec!["bin_cnt".to_string()],
            ..Default::default()
        },
    )
    .expect("cdc buggy");
    assert!(
        buggy_rep
            .findings
            .iter()
            .any(|f| f.severity == CdcSeverity::Error && f.kind == "multi_bit_cdc"),
        "expected multi_bit_cdc error on cdcforge_buggy_cdc, got {:?}",
        buggy_rep.findings
    );
    assert!(
        buggy_rep
            .gray_results
            .iter()
            .any(|g| g.signal == "bin_cnt" && matches!(g.status, GrayStatus::Fail { .. })),
        "expected bin_cnt to FAIL Gray-code check, got {:?}",
        buggy_rep.gray_results
    );
}

#[test]
fn cdcforge_vendor_slec_equivalence_all_6_fpgas_2s_and_3s() {
    let files = vec![rtl("cdcforge_sync_ff.sv"), rtl("cdcforge_vendor_wrappers.sv")];

    // 2-stage commercial/industrial FPGA targets vs GENERIC (STAGES=2)
    let mut gold2_opts = CompileOptions::for_files(files.clone());
    gold2_opts.top = Some("cdcforge_sync_generic".to_string());
    let gold2 = compile_to_ir(&gold2_opts).expect("compile generic 2s");

    for vendor_top in [
        "cdcforge_sync_xilinx",
        "cdcforge_sync_actel",
        "cdcforge_sync_lattice",
        "cdcforge_sync_gowin",
    ] {
        let mut gate_opts = CompileOptions::for_files(files.clone());
        gate_opts.top = Some(vendor_top.to_string());
        let gate = compile_to_ir(&gate_opts).expect("compile vendor 2s");

        let cfg = SlecConfig {
            reset: Some(("dst_rst_n".to_string(), 0)),
            reset_cycles: 1,
            depth: 10,
            solver: "z3".to_string(),
            ..Default::default()
        };
        let (_, outcome) = check_slec(&gold2, &gate, &cfg)
            .unwrap_or_else(|e| panic!("SLEC failed for {vendor_top}: {e}"));
        assert!(
            matches!(outcome, ProveOutcome::Proved { .. }),
            "expected {vendor_top} to be SLEC-equivalent to cdcforge_sync_generic, got {outcome:?}"
        );
    }

    // 3-stage space-flight rad-tolerant/rad-hard FPGA targets vs GENERIC (STAGES=3)
    let mut gold3_opts = CompileOptions::for_files(files.clone());
    gold3_opts.top = Some("cdcforge_sync_generic_3s".to_string());
    let gold3 = compile_to_ir(&gold3_opts).expect("compile generic 3s");

    for vendor_top in ["cdcforge_sync_rtg4", "cdcforge_sync_rtax"] {
        let mut gate_opts = CompileOptions::for_files(files.clone());
        gate_opts.top = Some(vendor_top.to_string());
        let gate = compile_to_ir(&gate_opts).expect("compile vendor 3s");

        let cfg = SlecConfig {
            reset: Some(("dst_rst_n".to_string(), 0)),
            reset_cycles: 1,
            depth: 10,
            solver: "z3".to_string(),
            ..Default::default()
        };
        let (_, outcome) = check_slec(&gold3, &gate, &cfg)
            .unwrap_or_else(|e| panic!("SLEC failed for {vendor_top}: {e}"));
        assert!(
            matches!(outcome, ProveOutcome::Proved { .. }),
            "expected {vendor_top} (STAGES=3) to be SLEC-equivalent to cdcforge_sync_generic_3s, got {outcome:?}"
        );
    }
}

#[test]
fn cdcforge_09_tang20k_selftest_core_proves() {
    let board_dir = cdcforge_root().join("boards").join("sipeed_tang20k");
    let vfc_file = board_dir.join("cdcforge_tang20k_selftest.vfc");
    let vfc_src = std::fs::read_to_string(&vfc_file).expect("read tang20k vfc");

    // Verify lossless Cameo.Formal round-trip on the full-ring contract
    let contract = parse_contract(&vfc_src).expect("parse tang20k vfc");
    let cameo_src = emit_cameo(&contract);
    let rt = parse_cameo_native(&cameo_src).expect("cameo roundtrip");
    assert_eq!(contract.invariants.len(), rt.invariants.len());

    let bin = env!("CARGO_BIN_EXE_veloformal");
    let mut cmd = Command::new(bin);
    cmd.current_dir(repo_root()).arg("contract");
    for f in [
        "cdcforge_sync_ff.sv",
        "cdcforge_reset_sync.sv",
        "cdcforge_pulse_sync.sv",
        "cdcforge_gray_sync.sv",
        "cdcforge_mcp_reg.sv",
        "cdcforge_async_fifo.sv",
        "cdcforge_bus_mailbox.sv",
        "cdcforge_skid_buffer.sv",
    ] {
        cmd.arg(rtl(f));
    }
    cmd.arg(board_dir.join("cdcforge_tang20k_selftest_core.sv"))
        .arg("--spec")
        .arg(&vfc_file)
        .arg("--top")
        .arg("cdcforge_tang20k_selftest_core")
        .arg("--vacuity");

    let out = cmd.output().expect("run veloformal contract on tang20k core");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "Tang 20K selftest core failed:\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}"
    );
    assert!(stdout.contains("PROVED"), "expected PROVED:\n{stdout}");
    assert!(!stdout.contains("UNREACHED"), "expected covers REACHED:\n{stdout}");
    assert!(
        !stdout.contains("VACUOUS\t") && !stdout.contains("\nVACUOUS "),
        "expected zero vacuous properties on Tang 20K selftest core:\n{stdout}"
    );
}

#[test]
fn cdcforge_10_trust_audit_4gate_passes() {
    let bin = env!("CARGO_BIN_EXE_veloformal");
    for (files, spec_name, top) in [
        (vec!["cdcforge_sync_ff.sv"], "cdcforge_sync_ff.vfc", "cdcforge_sync_ff"),
        (
            vec!["cdcforge_sync_ff.sv", "cdcforge_reset_sync.sv"],
            "cdcforge_reset_sync.vfc",
            "cdcforge_reset_sync",
        ),
    ] {
        let mut cmd = Command::new(bin);
        cmd.current_dir(repo_root()).arg("audit");
        for f in files {
            cmd.arg(rtl(f));
        }
        cmd.arg("--spec")
            .arg(contract_path(spec_name))
            .arg("--top")
            .arg(top)
            .arg("--format")
            .arg("json");
        let out = cmd.output().expect("run veloformal audit");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "4-gate audit failed on {top}:\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}"
        );
        assert!(
            stdout.contains("\"trustworthy\": true") || stdout.contains("\"trustworthy\":true"),
            "expected trustworthy == true on {top}:\n{stdout}"
        );
    }
}
