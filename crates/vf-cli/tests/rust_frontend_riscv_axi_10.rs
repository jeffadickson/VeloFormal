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
        let mut args = vec!["contract", "--frontend", &fe, "--no-formal"];
        args.extend_from_slice(extra_args);
        args.extend_from_slice(&["--spec", spec, "--solver", solver(), "--depth", depth, "--vacuity"]);
        let (code, out) = run_vf(&args);
        assert_eq!(code, 0, "Rust-frontend spec {spec} failed:\n{out}");
        assert!(out.contains("PROVED"), "expected PROVED for {spec}:\n{out}");
    }
}

#[test]
fn ex41_01_serv_bufreg_vfc_cameo_rust_frontend() {
    let d = "examples/41_rust_frontend_riscv_axi_10/01_serv_bufreg";
    check_vfc_and_cameo(&[&format!("{d}/serv_bufreg.v"), "--top", "serv_bufreg"], &format!("{d}/serv_bufreg.vfc"), &format!("{d}/serv_bufreg.cameo"), "6");
}

#[test]
fn ex41_02_serv_bufreg2_vfc_cameo_rust_frontend() {
    let d = "examples/41_rust_frontend_riscv_axi_10/02_serv_bufreg2";
    check_vfc_and_cameo(&[&format!("{d}/serv_bufreg2.v"), "--top", "serv_bufreg2"], &format!("{d}/serv_bufreg2.vfc"), &format!("{d}/serv_bufreg2.cameo"), "6");
}

#[test]
fn ex41_03_serv_ctrl_vfc_cameo_rust_frontend() {
    let d = "examples/41_rust_frontend_riscv_axi_10/03_serv_ctrl";
    check_vfc_and_cameo(&[&format!("{d}/serv_ctrl.v"), "--top", "serv_ctrl"], &format!("{d}/serv_ctrl.vfc"), &format!("{d}/serv_ctrl.cameo"), "6");
}

#[test]
fn ex41_04_serv_immdec_vfc_cameo_rust_frontend() {
    let d = "examples/41_rust_frontend_riscv_axi_10/04_serv_immdec";
    check_vfc_and_cameo(&[&format!("{d}/serv_immdec.v"), "--top", "serv_immdec"], &format!("{d}/serv_immdec.vfc"), &format!("{d}/serv_immdec.cameo"), "6");
}

#[test]
fn ex41_05_axi_register_rd_vfc_cameo_rust_frontend() {
    let d = "examples/41_rust_frontend_riscv_axi_10/05_axi_register_rd";
    check_vfc_and_cameo(&[&format!("{d}/axi_register_rd.v"), "--top", "axi_register_rd"], &format!("{d}/axi_register_rd.vfc"), &format!("{d}/axi_register_rd.cameo"), "8");
}

#[test]
fn ex41_06_axi_register_wr_vfc_cameo_rust_frontend() {
    let d = "examples/41_rust_frontend_riscv_axi_10/06_axi_register_wr";
    check_vfc_and_cameo(&[&format!("{d}/axi_register_wr.v"), "--top", "axi_register_wr"], &format!("{d}/axi_register_wr.vfc"), &format!("{d}/axi_register_wr.cameo"), "8");
}

#[test]
fn ex41_07_axis_stat_counter_vfc_cameo_rust_frontend() {
    let d = "examples/41_rust_frontend_riscv_axi_10/07_axis_stat_counter";
    check_vfc_and_cameo(&[&format!("{d}/axis_stat_counter.v"), "--top", "axis_stat_counter"], &format!("{d}/axis_stat_counter.vfc"), &format!("{d}/axis_stat_counter.cameo"), "8");
}

#[test]
fn ex41_08_axis_rate_limit_vfc_cameo_rust_frontend() {
    let d = "examples/41_rust_frontend_riscv_axi_10/08_axis_rate_limit";
    check_vfc_and_cameo(&[&format!("{d}/axis_rate_limit.v"), "--top", "axis_rate_limit"], &format!("{d}/axis_rate_limit.vfc"), &format!("{d}/axis_rate_limit.cameo"), "8");
}

#[test]
fn ex41_09_axis_frame_len_vfc_cameo_rust_frontend() {
    let d = "examples/41_rust_frontend_riscv_axi_10/09_axis_frame_len";
    check_vfc_and_cameo(&[&format!("{d}/axis_frame_len.v"), "--top", "axis_frame_len"], &format!("{d}/axis_frame_len.vfc"), &format!("{d}/axis_frame_len.cameo"), "8");
}

#[test]
fn ex41_10_cc_lossy_valid_to_stream_vfc_cameo_rust_frontend() {
    let d = "examples/41_rust_frontend_riscv_axi_10/10_cc_lossy_valid_to_stream";
    let inc = "examples/41_rust_frontend_riscv_axi_10/include";
    check_vfc_and_cameo(&["-I", inc, "-I", PULP_SHARED_INC, "-D", "COMMON_CELLS_ASSERTS_OFF", &format!("{d}/cc_lossy_valid_to_stream.sv"), "--top", "cc_lossy_valid_to_stream"], &format!("{d}/cc_lossy_valid_to_stream.vfc"), &format!("{d}/cc_lossy_valid_to_stream.cameo"), "8");
}
