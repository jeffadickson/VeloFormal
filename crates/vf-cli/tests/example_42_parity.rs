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
        .expect("execute veloformal");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn example_42_sva_throughout_accept_reject_across_frontends() {
    let dir = "examples/42_questa_sva_and_yosys_l2s_parity";
    // Prove clean IEEE 1800 SVA burst controller across all 3 `vfe` frontends (`rust`, `cpp`, `csharp`).
    for fe in ["rust", "cpp", "csharp"] {
        let (code, stdout, stderr) = run_vf(&[
            "prove",
            &format!("{dir}/tx_burst_sva.sv"),
            "--frontend",
            fe,
            "--engine",
            "auto",
        ]);
        assert_eq!(
            code, 0,
            "tx_burst_sva.sv failed on frontend `{fe}`:\n{stdout}\n{stderr}"
        );
        assert!(
            stdout.contains("PROVED"),
            "expected PROVED on frontend `{fe}`:\n{stdout}"
        );
    }

    // Cover complete burst transaction reaching `ack`.
    let (code_c, stdout_c, stderr_c) = run_vf(&[
        "cover",
        &format!("{dir}/tx_burst_sva.sv"),
        "--depth",
        "10",
    ]);
    assert_eq!(code_c, 0, "cover failed:\n{stdout_c}\n{stderr_c}");
    assert!(stdout_c.contains("REACHED"), "expected REACHED:\n{stdout_c}");

    // Buggy burst controller MUST fail `busy throughout (##2 ack)`!
    let (code_b, stdout_b, _stderr_b) = run_vf(&[
        "bmc",
        &format!("{dir}/tx_burst_sva_buggy.sv"),
        "--depth",
        "6",
    ]);
    assert_ne!(code_b, 0, "expected buggy throughout to FAIL:\n{stdout_b}");
    assert!(
        stdout_b.contains("FAIL") || stdout_b.contains("ap_throughout_catches_bug"),
        "expected FAIL output:\n{stdout_b}"
    );
}

#[test]
fn example_42_unbounded_sby_l2s_xcheck_and_questa_tcl() {
    let dir = "examples/42_questa_sva_and_yosys_l2s_parity";

    // 1. Multi-task `.sby` with unbounded `mode live` (`l2s` + COI pruning)
    let (code_sby, out_sby, err_sby) = run_vf(&[
        "sby",
        &format!("{dir}/fair_arbiter_l2s.sby"),
    ]);
    assert_eq!(code_sby, 0, "fair_arbiter_l2s.sby failed:\n{out_sby}\n{err_sby}");
    assert!(out_sby.contains("SBY [prove] PASS"), "{out_sby}");
    assert!(out_sby.contains("SBY [live] PASS"), "{out_sby}");
    assert!(out_sby.contains("unboundedly PROVED"), "{out_sby}");
    assert!(out_sby.contains("SBY [cover] PASS"), "{out_sby}");

    // 2. Bit-accurate X-Check shift (`X-FREE`) vs div-by-zero (`X-LEAK`)
    let (code_xf, out_xf, err_xf) = run_vf(&[
        "xcheck",
        &format!("{dir}/xcheck_alu_shift.sv"),
        "--target",
        "aligned_lsb",
    ]);
    assert_eq!(code_xf, 0, "xcheck aligned_lsb failed:\n{out_xf}\n{err_xf}");
    assert!(out_xf.contains("X-FREE"), "{out_xf}");

    let (code_xl, out_xl, _err_xl) = run_vf(&[
        "xcheck",
        &format!("{dir}/xcheck_alu_shift.sv"),
        "--target",
        "quot_out",
    ]);
    assert_ne!(code_xl, 0, "expected X-LEAK on quot_out:\n{out_xl}");
    assert!(out_xl.contains("X-LEAK"), "{out_xl}");

    // 3. Questa `.do` Tcl with `set`/`$var` expansion, `\` continuation, and `vlog -work work`
    let (code_tcl, out_tcl, err_tcl) = run_vf(&[
        "tcl",
        &format!("{dir}/questa_tcl_parity.do"),
    ]);
    assert_eq!(code_tcl, 0, "questa_tcl_parity.do failed:\n{out_tcl}\n{err_tcl}");
    assert!(out_tcl.contains("PROVED"), "{out_tcl}");
}
