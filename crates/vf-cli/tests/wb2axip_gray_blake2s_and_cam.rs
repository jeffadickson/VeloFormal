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
fn target_01_zipcpu_wb2axip_sfifo_and_wbarbiter() {
    let dir = "examples/33_wb2axip_gray_blake2s_and_cam_formal/01_zipcpu_wb2axip";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        "--no-formal",
        &format!("{dir}/sfifo.v"),
        "--top",
        "sfifo",
        "--spec",
        &format!("{dir}/sfifo.vfc"),
        "--solver",
        solver,
        "--depth",
        "18",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "sfifo.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
    assert!(
        out.contains("cover_witness_full"),
        "expected full-FIFO cover witness:\n{out}"
    );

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
fn target_02_pulp_gray_code_16_bijection_and_unit_distance() {
    let dir = "examples/33_wb2axip_gray_blake2s_and_cam_formal/02_pulp_gray_code";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/cc_binary_to_gray.sv"),
        &format!("{dir}/cc_gray_to_binary.sv"),
        &format!("{dir}/gray_code_16_harness.sv"),
        "--top",
        "gray_code_16_harness",
        "--spec",
        &format!("{dir}/gray_code_16.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "gray_code_16.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_03_secworks_blake2s_g_rfc7693() {
    let dir = "examples/33_wb2axip_gray_blake2s_and_cam_formal/03_secworks_blake2s";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/blake2s_G.v"),
        "--top",
        "blake2s_G",
        "--spec",
        &format!("{dir}/blake2s_G.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "blake2s_G.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_04_opentitan_prim_arbiter_ppc() {
    let dir = "examples/33_wb2axip_gray_blake2s_and_cam_formal/04_opentitan_arbiter";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        "-I",
        "examples/30_ecc_rvc_arbiter_and_crypto_formal/02_ibex_rvc_decoder",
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
        "6",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_arbiter_ppc.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "contract",
        "-I",
        "examples/30_ecc_rvc_arbiter_and_crypto_formal/02_ibex_rvc_decoder",
        "-D",
        "SYNTHESIS",
        &format!("{dir}/prim_arbiter_fixed.sv"),
        "--top",
        "prim_arbiter_fixed",
        "--spec",
        &format!("{dir}/prim_arbiter_fixed.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_arbiter_fixed.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_05_forencich_cam() {
    let dir = "examples/33_wb2axip_gray_blake2s_and_cam_formal/05_forencich_cam";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        "-G",
        "DATA_WIDTH=8",
        "-G",
        "ADDR_WIDTH=3",
        &format!("{dir}/priority_encoder.v"),
        &format!("{dir}/ram_dp.v"),
        &format!("{dir}/cam_bram.v"),
        &format!("{dir}/cam_srl.v"),
        &format!("{dir}/cam.v"),
        "--top",
        "cam",
        "--spec",
        &format!("{dir}/cam.vfc"),
        "--solver",
        solver,
        "--depth",
        "6",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "cam.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}
