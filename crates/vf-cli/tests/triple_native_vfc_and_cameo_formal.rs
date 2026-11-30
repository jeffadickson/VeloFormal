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
fn target_01_opentitan_prim_arbiter_tree_native_vfc_and_cameo() {
    let dir = "examples/38_triple_native_vfc_and_cameo_formal/01_opentitan_prim_arbiter_tree";
    let solver = preferred_solver();

    // 1. Native OpenTitan concurrent SVA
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
        "N=4",
        "-G",
        "DW=8",
        &format!("{dir}/prim_arbiter_tree.sv"),
        "--top",
        "prim_arbiter_tree",
    ]);
    assert_eq!(code, 0, "native prim_arbiter_tree failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired .vfc contract
    let (code, out) = run_vf(&[
        "contract",
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        "-G",
        "N=4",
        "-G",
        "DW=8",
        &format!("{dir}/prim_arbiter_tree.sv"),
        "--top",
        "prim_arbiter_tree",
        "--spec",
        &format!("{dir}/prim_arbiter_tree.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_arbiter_tree.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 3. Paired Cameo.Formal (.cameo) contract
    let (code, out) = run_vf(&[
        "contract",
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        "-G",
        "N=4",
        "-G",
        "DW=8",
        &format!("{dir}/prim_arbiter_tree.sv"),
        "--top",
        "prim_arbiter_tree",
        "--spec",
        &format!("{dir}/prim_arbiter_tree.cameo"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_arbiter_tree.cameo failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_02_opentitan_prim_ascon_round_vfc_and_cameo() {
    let dir = "examples/38_triple_native_vfc_and_cameo_formal/02_opentitan_prim_ascon_round";
    let solver = preferred_solver();

    // 1. Paired .vfc contract (320-bit NIST Ascon-128 round-0 golden vector)
    let (code, out) = run_vf(&[
        "contract",
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        &format!("{dir}/prim_ascon_pkg.sv"),
        &format!("{dir}/prim_ascon_sbox.sv"),
        &format!("{dir}/prim_ascon_round.sv"),
        "--top",
        "prim_ascon_round",
        "--spec",
        &format!("{dir}/prim_ascon_round.vfc"),
        "--solver",
        solver,
        "--depth",
        "4",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_ascon_round.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired Cameo.Formal (.cameo) contract
    let (code, out) = run_vf(&[
        "contract",
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        &format!("{dir}/prim_ascon_pkg.sv"),
        &format!("{dir}/prim_ascon_sbox.sv"),
        &format!("{dir}/prim_ascon_round.sv"),
        "--top",
        "prim_ascon_round",
        "--spec",
        &format!("{dir}/prim_ascon_round.cameo"),
        "--solver",
        solver,
        "--depth",
        "4",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_ascon_round.cameo failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_03_zipcpu_axilsafety_native_vfc_and_cameo() {
    let dir = "examples/38_triple_native_vfc_and_cameo_formal/03_zipcpu_axilsafety";
    let solver = preferred_solver();

    // 1. Native ZipCPU `ifdef FORMAL` (1,449-line AXI4-Lite Bus Firewall)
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
        "F_OPT_FAULTLESS=1",
        "-G",
        "OPT_SELF_RESET=0",
        "-G",
        "OPT_MIN_RESET=0",
        "-G",
        "OPT_TIMEOUT=4",
        &format!("{dir}/axilsafety.v"),
        &format!("{dir}/skidbuffer.v"),
        &format!("{dir}/faxil_slave.v"),
        &format!("{dir}/faxil_master.v"),
        "--top",
        "axilsafety",
    ]);
    assert_eq!(code, 0, "native axilsafety failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired .vfc contract
    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        "-G",
        "C_AXI_ADDR_WIDTH=28",
        "-G",
        "C_AXI_DATA_WIDTH=32",
        "-G",
        "OPT_TIMEOUT=4",
        "-G",
        "OPT_MIN_RESET=4",
        &format!("{dir}/axilsafety.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "axilsafety",
        "--spec",
        &format!("{dir}/axilsafety.vfc"),
        "--solver",
        solver,
        "--depth",
        "12",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axilsafety.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 3. Paired Cameo.Formal (.cameo) contract
    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        "-G",
        "C_AXI_ADDR_WIDTH=28",
        "-G",
        "C_AXI_DATA_WIDTH=32",
        "-G",
        "OPT_TIMEOUT=4",
        "-G",
        "OPT_MIN_RESET=4",
        &format!("{dir}/axilsafety.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "axilsafety",
        "--spec",
        &format!("{dir}/axilsafety.cameo"),
        "--solver",
        solver,
        "--depth",
        "12",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axilsafety.cameo failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_04_zipcpu_axisswitch_native_vfc_and_cameo() {
    let dir = "examples/38_triple_native_vfc_and_cameo_formal/04_zipcpu_axisswitch";
    let solver = preferred_solver();

    // 1. Native ZipCPU `ifdef FORMAL` (AXI-Lite controlled 4:1 AXI-Stream Switch)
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
        "NUM_STREAMS=4",
        "-G",
        "C_AXIS_DATA_WIDTH=8",
        &format!("{dir}/axisswitch.v"),
        &format!("{dir}/skidbuffer.v"),
        &format!("{dir}/faxil_slave.v"),
        "--top",
        "axisswitch",
    ]);
    assert_eq!(code, 0, "native axisswitch failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 2. Paired .vfc contract
    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        "-G",
        "NUM_STREAMS=4",
        "-G",
        "C_AXIS_DATA_WIDTH=8",
        &format!("{dir}/axisswitch.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "axisswitch",
        "--spec",
        &format!("{dir}/axisswitch.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axisswitch.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 3. Paired Cameo.Formal (.cameo) contract
    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        "-G",
        "NUM_STREAMS=4",
        "-G",
        "C_AXIS_DATA_WIDTH=8",
        &format!("{dir}/axisswitch.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "axisswitch",
        "--spec",
        &format!("{dir}/axisswitch.cameo"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axisswitch.cameo failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}
