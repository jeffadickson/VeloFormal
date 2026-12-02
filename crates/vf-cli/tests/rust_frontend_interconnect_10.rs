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
fn ex39_01_axilsingle_native_vfc_cameo_rust_frontend() {
    let d = "examples/39_rust_frontend_interconnect_10/01_axilsingle";
    let fe = active_frontend();
    let (code, out) = run_vf(&[
        "prove", "--frontend", &fe, "--solver", solver(), "--engine", "k-induction", "--depth", "15",
        "-D", "FORMAL", &format!("{d}/axilsingle.v"), &format!("{d}/skidbuffer.v"), &format!("{d}/sfifo.v"), &format!("{d}/faxil_slave.v"), &format!("{d}/faxil_master.v"),
        "--top", "axilsingle",
    ]);
    assert_eq!(code, 0, "native axilsingle failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");
    check_vfc_and_cameo(&[&format!("{d}/axilsingle.v"), &format!("{d}/skidbuffer.v"), &format!("{d}/sfifo.v"), "--top", "axilsingle"], &format!("{d}/axilsingle.vfc"), &format!("{d}/axilsingle.cameo"), "10");
}

#[test]
fn ex39_02_axildouble_native_vfc_cameo_rust_frontend() {
    let d = "examples/39_rust_frontend_interconnect_10/02_axildouble";
    let fe = active_frontend();
    let (code, out) = run_vf(&[
        "prove", "--frontend", &fe, "--solver", solver(), "--engine", "k-induction", "--depth", "15",
        "-D", "FORMAL", &format!("{d}/axildouble.v"), &format!("{d}/skidbuffer.v"), &format!("{d}/sfifo.v"), &format!("{d}/addrdecode.v"), &format!("{d}/faxil_slave.v"), &format!("{d}/faxil_master.v"),
        "--top", "axildouble",
    ]);
    assert_eq!(code, 0, "native axildouble failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");
    check_vfc_and_cameo(&[&format!("{d}/axildouble.v"), &format!("{d}/skidbuffer.v"), &format!("{d}/sfifo.v"), &format!("{d}/addrdecode.v"), "--top", "axildouble"], &format!("{d}/axildouble.vfc"), &format!("{d}/axildouble.cameo"), "10");
}

#[test]
fn ex39_03_axil2axis_native_vfc_cameo_rust_frontend() {
    let d = "examples/39_rust_frontend_interconnect_10/03_axil2axis";
    let fe = active_frontend();
    let (code, out) = run_vf(&[
        "prove", "--frontend", &fe, "--solver", solver(), "--engine", "k-induction", "--depth", "15",
        "-D", "FORMAL", "-G", "LGFIFO=3",
        &format!("{d}/axil2axis.v"), &format!("{d}/skidbuffer.v"), &format!("{d}/sfifo.v"), &format!("{d}/faxil_slave.v"),
        "--top", "axil2axis",
    ]);
    assert_eq!(code, 0, "native axil2axis failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");
    check_vfc_and_cameo(&["-G", "LGFIFO=3", &format!("{d}/axil2axis.v"), &format!("{d}/skidbuffer.v"), &format!("{d}/sfifo.v"), "--top", "axil2axis"], &format!("{d}/axil2axis.vfc"), &format!("{d}/axil2axis.cameo"), "10");
}

#[test]
fn ex39_04_axisrandom_native_vfc_cameo_rust_frontend() {
    let d = "examples/39_rust_frontend_interconnect_10/04_axisrandom";
    let fe = active_frontend();
    let (code, out) = run_vf(&[
        "prove", "--frontend", &fe, "--solver", solver(), "--engine", "k-induction", "--depth", "12",
        "-D", "FORMAL", &format!("{d}/axisrandom.v"), "--top", "axisrandom",
    ]);
    assert_eq!(code, 0, "native axisrandom failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");
    check_vfc_and_cameo(&[&format!("{d}/axisrandom.v"), "--top", "axisrandom"], &format!("{d}/axisrandom.vfc"), &format!("{d}/axisrandom.cameo"), "8");
}

#[test]
fn ex39_05_axisgfsm_vfc_cameo_rust_frontend() {
    let d = "examples/39_rust_frontend_interconnect_10/05_axisgfsm";
    check_vfc_and_cameo(&[&format!("{d}/axisgfsm.v"), "--top", "axisgfsm"], &format!("{d}/axisgfsm.vfc"), &format!("{d}/axisgfsm.cameo"), "8");
}

#[test]
fn ex39_06_axissafety_native_vfc_cameo_rust_frontend() {
    let d = "examples/39_rust_frontend_interconnect_10/06_axissafety";
    let fe = active_frontend();
    let (code, out) = run_vf(&[
        "prove", "--frontend", &fe, "--solver", solver(), "--engine", "k-induction", "--depth", "15",
        "-D", "FORMAL", &format!("{d}/axissafety.v"), "--top", "axissafety",
    ]);
    assert_eq!(code, 0, "native axissafety failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");
    check_vfc_and_cameo(&[&format!("{d}/axissafety.v"), "--top", "axissafety"], &format!("{d}/axissafety.vfc"), &format!("{d}/axissafety.cameo"), "8");
}

#[test]
fn ex39_07_axis_register_vfc_cameo_rust_frontend() {
    let d = "examples/39_rust_frontend_interconnect_10/07_axis_register";
    check_vfc_and_cameo(&[&format!("{d}/axis_register.v"), "--top", "axis_register"], &format!("{d}/axis_register.vfc"), &format!("{d}/axis_register.cameo"), "8");
}

#[test]
fn ex39_08_axis_mux_vfc_cameo_rust_frontend() {
    let d = "examples/39_rust_frontend_interconnect_10/08_axis_mux";
    check_vfc_and_cameo(&[&format!("{d}/axis_mux.v"), "--top", "axis_mux"], &format!("{d}/axis_mux.vfc"), &format!("{d}/axis_mux.cameo"), "8");
}

#[test]
fn ex39_09_axis_broadcast_vfc_cameo_rust_frontend() {
    let d = "examples/39_rust_frontend_interconnect_10/09_axis_broadcast";
    check_vfc_and_cameo(&["-G", "M_COUNT=2", &format!("{d}/axis_broadcast.v"), "--top", "axis_broadcast"], &format!("{d}/axis_broadcast.vfc"), &format!("{d}/axis_broadcast.cameo"), "8");
}

#[test]
fn ex39_10_axis_cobs_encode_vfc_cameo_rust_frontend() {
    let d = "examples/39_rust_frontend_interconnect_10/10_axis_cobs_encode";
    check_vfc_and_cameo(&[&format!("{d}/axis_fifo.v"), &format!("{d}/axis_cobs_encode.v"), "--top", "axis_cobs_encode"], &format!("{d}/axis_cobs_encode.vfc"), &format!("{d}/axis_cobs_encode.cameo"), "10");
}
