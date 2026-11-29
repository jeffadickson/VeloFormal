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
fn target_01_forencich_axil_ram() {
    let dir = "examples/32_forencich_silicon_suite/01_axil_ram";
    let solver = preferred_solver();
    let (code, out) = run_vf(&[
        "contract",
        "-G",
        "ADDR_WIDTH=6",
        &format!("{dir}/axil_ram.v"),
        "--top",
        "axil_ram",
        "--spec",
        &format!("{dir}/axil_ram.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axil_ram.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_02_forencich_axis_demux_and_cobs() {
    let dir = "examples/32_forencich_silicon_suite/02_axis_demux_and_cobs";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/axis_demux.v"),
        "--top",
        "axis_demux",
        "--spec",
        &format!("{dir}/axis_demux.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axis_demux.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/axis_cobs_decode.v"),
        "--top",
        "axis_cobs_decode",
        "--spec",
        &format!("{dir}/axis_cobs_decode.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axis_cobs_decode.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_03_forencich_uart_tx_and_rx() {
    let dir = "examples/32_forencich_silicon_suite/03_verilog_uart";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/uart_tx.v"),
        "--top",
        "uart_tx",
        "--spec",
        &format!("{dir}/uart_tx.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "uart_tx.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/uart_rx.v"),
        "--top",
        "uart_rx",
        "--spec",
        &format!("{dir}/uart_rx.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "uart_rx.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_04_forencich_i2c_master() {
    let dir = "examples/32_forencich_silicon_suite/04_verilog_i2c";
    let solver = preferred_solver();
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/i2c_master.v"),
        "--top",
        "i2c_master",
        "--spec",
        &format!("{dir}/i2c_master.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "i2c_master.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_05_forencich_axis_eth_fcs() {
    let dir = "examples/32_forencich_silicon_suite/05_eth_fcs";
    let solver = preferred_solver();
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/lfsr.v"),
        &format!("{dir}/axis_eth_fcs.v"),
        "--top",
        "axis_eth_fcs",
        "--spec",
        &format!("{dir}/axis_eth_fcs.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axis_eth_fcs.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}
