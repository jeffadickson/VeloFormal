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
fn target_01_litex_serv_alu_and_compdec() {
    let dir = "examples/31_litex_serv_axil_and_crc_formal/02_litex_serv_alu";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        "-G",
        "W=4",
        &format!("{dir}/serv_alu.v"),
        "--top",
        "serv_alu",
        "--spec",
        &format!("{dir}/serv_alu.vfc"),
        "--solver",
        solver,
        "--depth",
        "6",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "serv_alu.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/serv_compdec.v"),
        "--top",
        "serv_compdec",
        "--spec",
        &format!("{dir}/serv_compdec.vfc"),
        "--solver",
        solver,
        "--depth",
        "6",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "serv_compdec.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_02_verilog_axi_5channel_axil_register() {
    let dir = "examples/31_litex_serv_axil_and_crc_formal/03_verilog_axi_axil_register";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/axil_register_wr.v"),
        &format!("{dir}/axil_register_rd.v"),
        &format!("{dir}/axil_register.v"),
        "--top",
        "axil_register",
        "--spec",
        &format!("{dir}/axil_register.vfc"),
        "--solver",
        solver,
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axil_register.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
    assert!(
        out.contains("cover_witness_r_handshake"),
        "expected all 5 AXI4-Lite channels covered:\n{out}"
    );
}

#[test]
fn target_03_verilog_ethernet_ieee8023_crc32() {
    let dir = "examples/31_litex_serv_axil_and_crc_formal/04_verilog_ethernet_lfsr";

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/lfsr.v"),
        &format!("{dir}/lfsr_crc32_harness.sv"),
        "--top",
        "lfsr_crc32_harness",
        "--spec",
        &format!("{dir}/lfsr_crc32.vfc"),
        "--solver",
        "z3",
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "lfsr_crc32.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}
