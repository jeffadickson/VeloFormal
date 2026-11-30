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
fn target_01_wbarbiter_native_and_vfc() {
    let dir = "examples/35_native_vs_vfc_gap_hunt/01_zipcpu_wbarbiter_native";
    let solver = preferred_solver();

    // 1. Native multi-module Wishbone formal (wbarbiter + fwb_master + fwb_slave)
    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        &format!("{dir}/fwb_master.v"),
        &format!("{dir}/fwb_slave.v"),
        &format!("{dir}/wbarbiter.v"),
        "--top",
        "wbarbiter",
    ]);
    assert_eq!(code, 0, "native wbarbiter failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired non-invasive .vfc contract
    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        &format!("{dir}/wbarbiter.v"),
        "--top",
        "wbarbiter",
        "--spec",
        &format!("{dir}/wbarbiter.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "wbarbiter.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_02_axilgpio_native_and_vfc() {
    let dir = "examples/35_native_vs_vfc_gap_hunt/02_zipcpu_axilgpio_native";
    let solver = preferred_solver();

    // 1. Native multi-module AXI4-Lite slave formal (axilgpio + faxil_slave + faxil_register + skidbuffer)
    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        &format!("{dir}/skidbuffer.v"),
        &format!("{dir}/faxil_slave.v"),
        &format!("{dir}/faxil_register.v"),
        &format!("{dir}/axilgpio.v"),
        "--top",
        "axilgpio",
    ]);
    assert_eq!(code, 0, "native axilgpio failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired non-invasive .vfc contract
    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        &format!("{dir}/skidbuffer.v"),
        &format!("{dir}/axilgpio.v"),
        "--top",
        "axilgpio",
        "--spec",
        &format!("{dir}/axilgpio.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axilgpio.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_03_opentitan_prim_arbiter_ppc_native_sva_and_vfc() {
    let dir = "examples/35_native_vs_vfc_gap_hunt/03_opentitan_native_sva";
    let solver = preferred_solver();

    // 1. Native OpenTitan concurrent SVA (including RoundRobin_A with leading `##1 ... |-> ...`)
    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "-I",
        dir,
        &format!("{dir}/prim_util_pkg.sv"),
        &format!("{dir}/prim_leading_one_ppc.sv"),
        &format!("{dir}/prim_arbiter_ppc.sv"),
        "--top",
        "prim_arbiter_ppc",
    ]);
    assert_eq!(code, 0, "native prim_arbiter_ppc SVA failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired non-invasive .vfc contract (including round_robin_fairness)
    let (code, out) = run_vf(&[
        "contract",
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        &format!("{dir}/prim_util_pkg.sv"),
        &format!("{dir}/prim_leading_one_ppc.sv"),
        &format!("{dir}/prim_arbiter_ppc.sv"),
        "--top",
        "prim_arbiter_ppc",
        "--spec",
        &format!("{dir}/prim_arbiter_ppc.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_arbiter_ppc.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}
