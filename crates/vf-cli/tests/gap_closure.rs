use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn run_vf(args: &[&str]) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_veloformal");
    let out = Command::new(bin)
        .current_dir(repo_root())
        .args(args)
        .output()
        .expect("failed to execute veloformal");
    let code = out.status.code().unwrap_or(-1);
    (
        code,
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn phase1_source_spans_in_mutate_json() {
    let (code, stdout, stderr) = run_vf(&[
        "mutate",
        "examples/18_vfc_contracts/counter.sv",
        "--spec",
        "examples/18_vfc_contracts/counter.vfc",
        "-G",
        "MAX_VAL=5",
        "--max-mutants",
        "4",
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "mutate failed:\n{stdout}\n{stderr}");
    let rep: Value = serde_json::from_str(&stdout).expect("valid JSON");
    let has_sv_loc = rep["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| {
            m["source"]
                .as_str()
                .is_some_and(|s| s.contains("counter.sv:"))
        });
    assert!(has_sv_loc, "expected counter.sv:<line> source span in {rep}");
}

#[test]
fn phase2_unbounded_liveness_and_hybrid_fuzz_bmc() {
    // 1. Starving design must still fail under `--engine l2s`.
    let (code, stdout, stderr) = run_vf(&[
        "live",
        "tests/verilog/liveness_starve.sv",
        "--engine",
        "l2s",
        "--depth",
        "10",
    ]);
    assert_eq!(code, 1, "expected starving lasso FAIL:\n{stdout}\n{stderr}");
    assert!(stdout.contains("FAIL"), "{stdout}");

    // 2. Hybrid fuzz + BMC catches counter_fail.sv quickly.
    let (code2, stdout2, stderr2) = run_vf(&[
        "bmc",
        "tests/verilog/counter_fail.sv",
        "--depth",
        "10",
        "--fuzz-cycles",
        "200",
    ]);
    assert_eq!(code2, 1, "expected counter_fail FAIL:\n{stdout2}\n{stderr2}");
    assert!(stdout2.contains("FAIL"), "{stdout2}");
}

#[test]
fn phase3_structural_rtl_formal_coverage() {
    let (code, stdout, stderr) = run_vf(&[
        "formal-cov",
        "examples/18_vfc_contracts/counter.sv",
        "-G",
        "MAX_VAL=5",
        "--kinds",
        "branch,toggle",
        "--depth",
        "8",
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "formal-cov failed:\n{stdout}\n{stderr}");
    let rep: Value = serde_json::from_str(&stdout).expect("valid formal-cov JSON");
    assert!(rep["total"].as_u64().unwrap_or(0) > 0);
    assert!(rep["reachable"].as_u64().unwrap_or(0) > 0);
    assert!(rep["by_kind"]["branch"].is_object());
    assert!(rep["by_kind"]["toggle"].is_object());
}

#[test]
fn phase4_regcheck_protocols_and_policies() {
    use vf_apps::regcheck::{AccessPolicy, RegProtocol};
    assert_eq!(RegProtocol::parse("axi4_lite").unwrap(), RegProtocol::Axi4Lite);
    assert_eq!(RegProtocol::parse("tilelink_ul").unwrap(), RegProtocol::TileLinkUl);
    assert_eq!(RegProtocol::parse("wishbone_b4").unwrap(), RegProtocol::WishboneB4);
    assert_eq!(AccessPolicy::parse("W0C").unwrap(), AccessPolicy::W0c);
    assert_eq!(AccessPolicy::parse("W0S").unwrap(), AccessPolicy::W0s);
    assert_eq!(AccessPolicy::parse("W1T").unwrap(), AccessPolicy::W1t);
    assert_eq!(AccessPolicy::parse("RC").unwrap(), AccessPolicy::Rc);
    assert_eq!(AccessPolicy::parse("RS").unwrap(), AccessPolicy::Rs);
}

#[test]
fn phase5_and_6_native_pdr_witness_cert_and_independent_verify() {
    let cert_path = std::env::temp_dir().join(format!("vf_witness_cert_{}.json", std::process::id()));
    let _ = fs::remove_file(&cert_path);

    // 1. Prove non-inductive invariant using pure-Rust `native-pdr` and emit witness certificate.
    let (code, stdout, stderr) = run_vf(&[
        "prove",
        "tests/verilog/pdr_non_inductive.sv",
        "--engine",
        "native-pdr",
        "--emit-cert",
        cert_path.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "native-pdr prove failed:\n{stdout}\n{stderr}");
    assert!(stdout.contains("PROVED"), "{stdout}");
    assert!(cert_path.exists(), "expected certificate file to be written");

    // 2. Independently verify the emitted certificate (MAC + 3 inductive obligations).
    let (vcode, vout, verr) = run_vf(&["verify-cert", cert_path.to_str().unwrap()]);
    assert_eq!(vcode, 0, "verify-cert failed:\n{vout}\n{verr}");
    assert!(vout.contains("MAC OK"), "{vout}");
    assert!(vout.contains("WITNESS VERIFIED"), "{vout}");

    // 3. Tampering with the certificate must fail `verify-cert`.
    let orig = fs::read_to_string(&cert_path).unwrap();
    let tampered = orig.replace("PROVED", "TAMPERED");
    fs::write(&cert_path, tampered).unwrap();
    let (tcode, _tout, _terr) = run_vf(&["verify-cert", cert_path.to_str().unwrap()]);
    assert_ne!(tcode, 0, "tampered certificate must be rejected");

    let _ = fs::remove_file(&cert_path);
}
