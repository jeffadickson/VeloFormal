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
fn mcy_cli_json_db_cache_and_categories() {
    let db_path = std::env::temp_dir().join(format!("vf_cli_mcy_db_{}.json", std::process::id()));
    let _ = fs::remove_file(&db_path);

    // 1. First run: populate DB and verify rich JSON schema + category filtering.
    let (code, stdout, stderr) = run_vf(&[
        "mutate",
        "examples/18_vfc_contracts/counter.sv",
        "--spec",
        "examples/18_vfc_contracts/counter.vfc",
        "-G",
        "MAX_VAL=5",
        "--max-mutants",
        "6",
        "--categories",
        "cmp,arith,ff",
        "--db",
        db_path.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "mutate failed:\n{stdout}\n{stderr}");
    let rep1: Value = serde_json::from_str(&stdout).expect("valid JSON report");
    assert_eq!(rep1["cached_hits"].as_u64(), Some(0));
    assert!(rep1["total"].as_u64().unwrap_or(0) > 0);
    assert!(rep1["tag_counts"].is_object());
    for m in rep1["mutants"].as_array().unwrap() {
        let cat = m["category"].as_str().unwrap();
        assert!(
            matches!(cat, "cmp" | "arith" | "ff"),
            "unexpected category {cat}"
        );
        assert!(!m["target"].as_str().unwrap().is_empty());
        assert!(!m["fingerprint"].as_str().unwrap().is_empty());
    }

    // 2. Second run with same DB: 100% cache hit!
    let (code2, stdout2, stderr2) = run_vf(&[
        "mutate",
        "examples/18_vfc_contracts/counter.sv",
        "--spec",
        "examples/18_vfc_contracts/counter.vfc",
        "-G",
        "MAX_VAL=5",
        "--max-mutants",
        "6",
        "--categories",
        "cmp,arith,ff",
        "--db",
        db_path.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(code2, 0, "cached mutate failed:\n{stdout2}\n{stderr2}");
    let rep2: Value = serde_json::from_str(&stdout2).expect("valid cached JSON report");
    let non_nochange =
        rep2["total"].as_u64().unwrap() - rep2["nochange"].as_u64().unwrap();
    assert_eq!(rep2["cached_hits"].as_u64(), Some(non_nochange));

    let _ = fs::remove_file(&db_path);
}

#[test]
fn mcy_cli_hybrid_sim_cmd_and_min_score_gating() {
    // Pure simulation mode (no --spec) with --sim-cmd that kills every mutant by verifying VF_MUTANT_SV.
    let (code, stdout, stderr) = run_vf(&[
        "mutate",
        "examples/18_vfc_contracts/counter.sv",
        "-G",
        "MAX_VAL=5",
        "--max-mutants",
        "3",
        "--categories",
        "ff",
        "--no-equiv",
        "--sim-cmd",
        "grep -q 'module counter' \"$VF_MUTANT_SV\" && exit 1 || exit 0",
        "--min-score",
        "90",
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "hybrid sim mutate failed:\n{stdout}\n{stderr}");
    let rep: Value = serde_json::from_str(&stdout).expect("valid JSON report");
    assert!(rep["killed_sim"].as_u64().unwrap_or(0) > 0);
    assert_eq!(rep["score_percent"].as_f64().unwrap_or(0.0), 100.0);

    // Verify --min-score fails with non-zero exit when sim_cmd passes everything (0% killed).
    let (code_fail, _stdout_fail, _stderr_fail) = run_vf(&[
        "mutate",
        "examples/18_vfc_contracts/counter.sv",
        "-G",
        "MAX_VAL=5",
        "--max-mutants",
        "2",
        "--categories",
        "ff",
        "--no-equiv",
        "--sim-cmd",
        "exit 0",
        "--min-score",
        "50",
        "--format",
        "json",
    ]);
    assert_ne!(code_fail, 0, "expected non-zero exit when below --min-score");
}
