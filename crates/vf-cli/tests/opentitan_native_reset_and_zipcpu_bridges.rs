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
fn target_01_opentitan_prim_fifo_sync_native_reset_and_vfc() {
    let dir = "examples/36_opentitan_native_reset_and_zipcpu_bridges/01_opentitan_fifo_native_sva";
    let solver = preferred_solver();

    // 1. Native OpenTitan concurrent SVA using `veloformal prove --reset rst_ni=0`
    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "--reset",
        "rst_ni=0",
        "-I",
        dir,
        &format!("{dir}/prim_util_pkg.sv"),
        &format!("{dir}/prim_fifo_sync_cnt.sv"),
        &format!("{dir}/prim_fifo_sync.sv"),
        "--top",
        "prim_fifo_sync",
    ]);
    assert_eq!(code, 0, "native prim_fifo_sync SVA failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired non-invasive .vfc contract
    let (code, out) = run_vf(&[
        "contract",
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        &format!("{dir}/prim_util_pkg.sv"),
        &format!("{dir}/prim_fifo_sync_cnt.sv"),
        &format!("{dir}/prim_fifo_sync.sv"),
        "--top",
        "prim_fifo_sync",
        "--spec",
        &format!("{dir}/prim_fifo_sync.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_fifo_sync.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_02_zipcpu_axilempty_native_and_vfc() {
    let dir = "examples/36_opentitan_native_reset_and_zipcpu_bridges/02_zipcpu_axilempty";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        &format!("{dir}/faxil_slave.v"),
        &format!("{dir}/axilempty.v"),
        "--top",
        "axilempty",
    ]);
    assert_eq!(code, 0, "native axilempty failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        &format!("{dir}/axilempty.v"),
        "--top",
        "axilempty",
        "--spec",
        &format!("{dir}/axilempty.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axilempty.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_03_zipcpu_axil2apb_bridge_native_and_vfc() {
    let dir = "examples/36_opentitan_native_reset_and_zipcpu_bridges/03_zipcpu_axil2apb";
    let solver = preferred_solver();

    // 1. Native AXI4-Lite <-> AMBA APB bridge formal proof (faxil_slave + fapb_master)
    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        &format!("{dir}/skidbuffer.v"),
        &format!("{dir}/faxil_slave.v"),
        &format!("{dir}/fapb_master.v"),
        &format!("{dir}/axil2apb.v"),
        "--top",
        "axil2apb",
    ]);
    assert_eq!(code, 0, "native axil2apb failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired non-invasive .vfc contract (AXI4-Lite + AMBA APB properties)
    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        &format!("{dir}/skidbuffer.v"),
        &format!("{dir}/axil2apb.v"),
        "--top",
        "axil2apb",
        "--spec",
        &format!("{dir}/axil2apb.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axil2apb.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_04_opentitan_prim_onehot_check_native_reset_and_vfc() {
    let dir = "examples/36_opentitan_native_reset_and_zipcpu_bridges/04_opentitan_onehot_check_native";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "--reset",
        "rst_ni=0",
        "-G",
        "EnableAlertTriggerSVA=0",
        "-I",
        dir,
        &format!("{dir}/prim_onehot_check.sv"),
        "--top",
        "prim_onehot_check",
    ]);
    assert_eq!(code, 0, "native prim_onehot_check SVA failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "contract",
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        &format!("{dir}/prim_onehot_check.sv"),
        "--top",
        "prim_onehot_check",
        "--spec",
        &format!("{dir}/prim_onehot_check.vfc"),
        "--solver",
        solver,
        "--depth",
        "4",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_onehot_check.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}
