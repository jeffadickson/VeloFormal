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

fn solver() -> &'static str {
    if vf_smt::solver::is_solver_available("bitwuzla") {
        "bitwuzla"
    } else {
        "z3"
    }
}

fn active_frontend() -> String {
    std::env::var("VF_FRONTEND").unwrap_or_else(|_| "rust".to_string())
}

const PULP_SHARED_INC: &str =
    "examples/27_industry_silicon_formal_benchmarks/04_pulp_common_cells/include";

fn check_vfc_and_cameo(extra_args: &[&str], vfc: &str, cameo: &str, depth: &str) {
    let fe = active_frontend();
    for spec in [vfc, cameo] {
        let mut args = vec!["contract", "--frontend", &fe];
        args.extend_from_slice(extra_args);
        args.extend_from_slice(&["--spec", spec, "--solver", solver(), "--depth", depth, "--vacuity"]);
        let (code, out) = run_vf(&args);
        assert_eq!(code, 0, "Rust-frontend spec {spec} failed:\n{out}");
        assert!(out.contains("PROVED"), "expected PROVED for {spec}:\n{out}");
    }
}

#[test]
fn ex40_01_prim_edge_detector_vfc_cameo_rust_frontend() {
    let d = "examples/40_rust_frontend_security_pulp_10/01_prim_edge_detector";
    check_vfc_and_cameo(&["-I", d, "-D", "SYNTHESIS", "-G", "EnSync=0", &format!("{d}/prim_flop.sv"), &format!("{d}/prim_edge_detector.sv"), "--top", "prim_edge_detector"], &format!("{d}/prim_edge_detector.vfc"), &format!("{d}/prim_edge_detector.cameo"), "8");
}

#[test]
fn ex40_02_prim_blanker_vfc_cameo_rust_frontend() {
    let d = "examples/40_rust_frontend_security_pulp_10/02_prim_blanker";
    check_vfc_and_cameo(&["-G", "Width=8", &format!("{d}/prim_and2.sv"), &format!("{d}/prim_blanker.sv"), "--top", "prim_blanker"], &format!("{d}/prim_blanker.vfc"), &format!("{d}/prim_blanker.cameo"), "4");
}

#[test]
fn ex40_03_prim_dom_and_2share_vfc_cameo_rust_frontend() {
    let d = "examples/40_rust_frontend_security_pulp_10/03_prim_dom_and_2share";
    check_vfc_and_cameo(&["-I", d, "-D", "SYNTHESIS", "-G", "DW=8", &format!("{d}/prim_xor2.sv"), &format!("{d}/prim_flop.sv"), &format!("{d}/prim_flop_en.sv"), &format!("{d}/prim_dom_and_2share.sv"), "--top", "prim_dom_and_2share"], &format!("{d}/prim_dom_and_2share.vfc"), &format!("{d}/prim_dom_and_2share.cameo"), "8");
}

#[test]
fn ex40_04_prim_ascon_sbox_vfc_cameo_rust_frontend() {
    let d = "examples/40_rust_frontend_security_pulp_10/04_prim_ascon_sbox";
    check_vfc_and_cameo(&[&format!("{d}/prim_ascon_sbox.sv"), "--top", "prim_ascon_sbox"], &format!("{d}/prim_ascon_sbox.vfc"), &format!("{d}/prim_ascon_sbox.cameo"), "4");
}

#[test]
fn ex40_05_prim_diff_decode_vfc_cameo_rust_frontend() {
    let d = "examples/40_rust_frontend_security_pulp_10/05_prim_diff_pair";
    check_vfc_and_cameo(&["-I", d, "-D", "SYNTHESIS", "-G", "AsyncOn=0", "-G", "SkewCycles=0", &format!("{d}/prim_flop.sv"), &format!("{d}/prim_xnor2.sv"), &format!("{d}/prim_diff_decode.sv"), "--top", "prim_diff_decode"], &format!("{d}/prim_diff_decode.vfc"), &format!("{d}/prim_diff_decode.cameo"), "8");
}

#[test]
fn ex40_06_cc_edge_detect_vfc_cameo_rust_frontend() {
    let d = "examples/40_rust_frontend_security_pulp_10/06_cc_edge_detect";
    let inc = "examples/40_rust_frontend_security_pulp_10/include";
    check_vfc_and_cameo(&["-I", inc, "-I", PULP_SHARED_INC, &format!("{d}/tc_sync.sv"), &format!("{d}/cc_sync_wedge.sv"), &format!("{d}/cc_edge_detect.sv"), "--top", "cc_edge_detect"], &format!("{d}/cc_edge_detect.vfc"), &format!("{d}/cc_edge_detect.cameo"), "8");
}

#[test]
fn ex40_07_cc_heaviside_vfc_cameo_rust_frontend() {
    let d = "examples/40_rust_frontend_security_pulp_10/07_cc_heaviside";
    check_vfc_and_cameo(&["-G", "Width=8", &format!("{d}/cc_pkg.sv"), &format!("{d}/cc_heaviside.sv"), "--top", "cc_heaviside"], &format!("{d}/cc_heaviside.vfc"), &format!("{d}/cc_heaviside.cameo"), "4");
}

#[test]
fn ex40_08_cc_lfsr_8bit_vfc_cameo_rust_frontend() {
    let d = "examples/40_rust_frontend_security_pulp_10/08_cc_lfsr_8bit";
    let inc = "examples/40_rust_frontend_security_pulp_10/include";
    check_vfc_and_cameo(&["-I", inc, "-I", PULP_SHARED_INC, "-D", "COMMON_CELLS_ASSERTS_OFF", &format!("{d}/cc_lfsr_8bit.sv"), "--top", "cc_lfsr_8bit"], &format!("{d}/cc_lfsr_8bit.vfc"), &format!("{d}/cc_lfsr_8bit.cameo"), "8");
}

#[test]
fn ex40_09_cc_lfsr_16bit_vfc_cameo_rust_frontend() {
    let d = "examples/40_rust_frontend_security_pulp_10/09_cc_lfsr_16bit";
    let inc = "examples/40_rust_frontend_security_pulp_10/include";
    check_vfc_and_cameo(&["-I", inc, "-I", PULP_SHARED_INC, "-D", "COMMON_CELLS_ASSERTS_OFF", "-G", "Width=8", &format!("{d}/cc_lfsr_16bit.sv"), "--top", "cc_lfsr_16bit"], &format!("{d}/cc_lfsr_16bit.vfc"), &format!("{d}/cc_lfsr_16bit.cameo"), "8");
}

#[test]
fn ex40_10_cc_fall_through_reg_vfc_cameo_rust_frontend() {
    let d = "examples/40_rust_frontend_security_pulp_10/10_cc_fall_through_reg";
    let inc = "examples/40_rust_frontend_security_pulp_10/include";
    check_vfc_and_cameo(&["-I", inc, "-I", PULP_SHARED_INC, "-D", "COMMON_CELLS_ASSERTS_OFF", &format!("{d}/cc_pkg.sv"), &format!("{d}/cc_fifo.sv"), &format!("{d}/cc_fall_through_register.sv"), "--top", "cc_fall_through_register"], &format!("{d}/cc_fall_through_register.vfc"), &format!("{d}/cc_fall_through_register.cameo"), "8");
}
