use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn run_vf(args: &[&str]) -> (i32, String) {
    let bin = env!("CARGO_BIN_EXE_veloformal");
    let out = Command::new(bin)
        .current_dir(repo_root())
        .args(args)
        .output()
        .expect("failed to execute veloformal");
    let code = out.status.code().unwrap_or(-1);
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (code, combined)
}

fn preferred_solver() -> &'static str {
    if vf_smt::solver::is_solver_available("bitwuzla") {
        "bitwuzla"
    } else {
        "z3"
    }
}

#[test]
fn target_01_zipcpu_wb2axip_native_ifdef_formal() {
    let dir = "examples/34_native_sby_sva_and_formal_compat/01_zipcpu_wb2axip_sby";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        &format!("{dir}/sfifo.v"),
        "--top",
        "sfifo",
    ]);
    assert_eq!(code, 0, "native sfifo.v failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "-D",
        "SKIDBUFFER",
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "skidbuffer",
    ]);
    assert_eq!(code, 0, "native skidbuffer.v failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "-D",
        "SKIDBUFFER",
        "-G",
        "OPT_LOWPOWER=1",
        "-G",
        "OPT_OUTREG=1",
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "skidbuffer",
    ]);
    assert_eq!(code, 0, "native skidbuffer.v (lowpower+outreg) failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "-D",
        "ADDRDECODE",
        &format!("{dir}/addrdecode.v"),
        "--top",
        "addrdecode",
    ]);
    assert_eq!(code, 0, "native addrdecode.v failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_02_yosyshq_native_sby_fib_and_indinv() {
    let dir = "examples/34_native_sby_sva_and_formal_compat/02_yosyshq_sby_demos";

    let (code, out) = run_vf(&["sby", &format!("{dir}/fib.sby")]);
    assert_eq!(code, 0, "native fib.sby failed:\n{out}");
    assert!(out.contains("SBY [cover] PASS"), "expected cover PASS:\n{out}");
    assert!(out.contains("SBY [prove] PASS"), "expected prove PASS:\n{out}");
    assert!(out.contains("SBY [live] PASS"), "expected live PASS:\n{out}");

    let (code, out) = run_vf(&["sby", &format!("{dir}/prove_p0.sby")]);
    assert_eq!(code, 0, "native prove_p0.sby failed:\n{out}");
    assert!(out.contains("SBY [p0] PASS"), "expected p0 PASS:\n{out}");
    assert!(out.contains("SBY [p2] PASS"), "expected p2 PASS:\n{out}");
}

#[test]
fn target_03_opentitan_native_concurrent_sva() {
    let dir = "examples/34_native_sby_sva_and_formal_compat/03_opentitan_native_sva";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "-I",
        dir,
        &format!("{dir}/prim_arbiter_fixed.sv"),
        "--top",
        "prim_arbiter_fixed",
    ]);
    assert_eq!(code, 0, "native concurrent SVA prim_arbiter_fixed.sv failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "-I",
        dir,
        "-D",
        "YOSYS",
        &format!("{dir}/prim_onehot_enc.sv"),
        "--top",
        "prim_onehot_enc",
    ]);
    assert_eq!(code, 0, "native SVA prim_onehot_enc.sv failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}
