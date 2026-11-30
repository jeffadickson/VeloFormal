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
fn target_01_zipcpu_axilrd2wbsp_native_and_vfc() {
    let dir = "examples/37_bridges_security_counters_and_false_loop_hunt/01_zipcpu_axilrd2wbsp";
    let solver = preferred_solver();

    // 1. Native ZipCPU `ifdef FORMAL` (axilrd2wbsp + skidbuffer + faxil_slave + fwb_master)
    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "--engine",
        "k-induction",
        "--depth",
        "20",
        "-D",
        "FORMAL",
        "-G",
        "C_AXI_DATA_WIDTH=32",
        "-G",
        "C_AXI_ADDR_WIDTH=28",
        "-G",
        "LGFIFO=3",
        &format!("{dir}/axilrd2wbsp.v"),
        &format!("{dir}/skidbuffer.v"),
        &format!("{dir}/faxil_slave.v"),
        &format!("{dir}/fwb_master.v"),
        "--top",
        "axilrd2wbsp",
    ]);
    assert_eq!(code, 0, "native axilrd2wbsp failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired non-invasive .vfc contract
    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        "-G",
        "C_AXI_DATA_WIDTH=32",
        "-G",
        "C_AXI_ADDR_WIDTH=28",
        "-G",
        "LGFIFO=3",
        &format!("{dir}/axilrd2wbsp.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "axilrd2wbsp",
        "--spec",
        &format!("{dir}/axilrd2wbsp.vfc"),
        "--solver",
        solver,
        "--depth",
        "12",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axilrd2wbsp.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_02_zipcpu_axilwr2wbsp_native_and_vfc() {
    let dir = "examples/37_bridges_security_counters_and_false_loop_hunt/02_zipcpu_axilwr2wbsp";
    let solver = preferred_solver();

    // 1. Native ZipCPU `ifdef FORMAL` (axilwr2wbsp + skidbuffer + faxil_slave + fwb_master)
    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "--engine",
        "k-induction",
        "--depth",
        "20",
        "-D",
        "FORMAL",
        "-G",
        "C_AXI_DATA_WIDTH=32",
        "-G",
        "C_AXI_ADDR_WIDTH=28",
        "-G",
        "LGFIFO=3",
        &format!("{dir}/axilwr2wbsp.v"),
        &format!("{dir}/skidbuffer.v"),
        &format!("{dir}/faxil_slave.v"),
        &format!("{dir}/fwb_master.v"),
        "--top",
        "axilwr2wbsp",
    ]);
    assert_eq!(code, 0, "native axilwr2wbsp failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired non-invasive .vfc contract
    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        "-G",
        "C_AXI_DATA_WIDTH=32",
        "-G",
        "C_AXI_ADDR_WIDTH=28",
        "-G",
        "LGFIFO=3",
        &format!("{dir}/axilwr2wbsp.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "axilwr2wbsp",
        "--spec",
        &format!("{dir}/axilwr2wbsp.vfc"),
        "--solver",
        solver,
        "--depth",
        "12",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axilwr2wbsp.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_03_opentitan_prim_count_native_sva_and_vfc() {
    let dir = "examples/37_bridges_security_counters_and_false_loop_hunt/03_opentitan_prim_count";
    let solver = preferred_solver();

    // 1. Native OpenTitan concurrent SVA (Saturate=1)
    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "--reset",
        "rst_ni=0",
        "-I",
        dir,
        "-D",
        "INC_ASSERT",
        "-G",
        "Width=8",
        "-G",
        "EnableAlertTriggerSVA=0",
        &format!("{dir}/prim_count_pkg.sv"),
        &format!("{dir}/prim_flop.sv"),
        &format!("{dir}/prim_count.sv"),
        "--top",
        "prim_count",
    ]);
    assert_eq!(code, 0, "native prim_count (Saturate=1) failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Native OpenTitan concurrent SVA (Saturate=0, wrapping mode)
    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "--reset",
        "rst_ni=0",
        "-I",
        dir,
        "-D",
        "INC_ASSERT",
        "-G",
        "Width=8",
        "-G",
        "Saturate=0",
        "-G",
        "EnableAlertTriggerSVA=0",
        &format!("{dir}/prim_count_pkg.sv"),
        &format!("{dir}/prim_flop.sv"),
        &format!("{dir}/prim_count.sv"),
        "--top",
        "prim_count",
    ]);
    assert_eq!(code, 0, "native prim_count (Saturate=0) failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 3. Paired non-invasive .vfc contract
    let (code, out) = run_vf(&[
        "contract",
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        "-G",
        "Width=8",
        "-G",
        "EnableAlertTriggerSVA=0",
        &format!("{dir}/prim_count_pkg.sv"),
        &format!("{dir}/prim_flop.sv"),
        &format!("{dir}/prim_count.sv"),
        "--top",
        "prim_count",
        "--spec",
        &format!("{dir}/prim_count.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_count.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_04_opentitan_prim_crc32_vfc() {
    let dir = "examples/37_bridges_security_counters_and_false_loop_hunt/04_opentitan_prim_crc32";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        &format!("{dir}/prim_crc32.sv"),
        "--top",
        "prim_crc32",
        "--spec",
        &format!("{dir}/prim_crc32.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_crc32.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_05_zipcpu_axisbroadcast_native_and_vfc() {
    let dir = "examples/37_bridges_security_counters_and_false_loop_hunt/05_zipcpu_axisbroadcast";
    let solver = preferred_solver();

    // 1. Native ZipCPU `ifdef FORMAL` (axisbroadcast + sfifo + skidbuffer)
    // Exercises both fixes: vf-ir constant/absorbing-element folding (breaks false comb loop
    // in parameterized sfifo) + indexed part-select (+:) in vf-slang lower_comb_lhs.
    let (code, out) = run_vf(&[
        "prove",
        "--solver",
        solver,
        "--engine",
        "k-induction",
        "--depth",
        "15",
        "-D",
        "FORMAL",
        "-G",
        "C_AXIS_DATA_WIDTH=8",
        "-G",
        "NM=2",
        "-G",
        "LGFIFO=4",
        &format!("{dir}/axisbroadcast.v"),
        &format!("{dir}/sfifo.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "axisbroadcast",
    ]);
    assert_eq!(code, 0, "native axisbroadcast failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired non-invasive .vfc contract
    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        "-G",
        "C_AXIS_DATA_WIDTH=8",
        "-G",
        "NM=2",
        "-G",
        "LGFIFO=2",
        &format!("{dir}/axisbroadcast.v"),
        &format!("{dir}/sfifo.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "axisbroadcast",
        "--spec",
        &format!("{dir}/axisbroadcast.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axisbroadcast.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}
