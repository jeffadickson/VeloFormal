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
fn target_01_opentitan_secded_39_32_ecc() {
    let dir = "examples/30_ecc_rvc_arbiter_and_crypto_formal/01_opentitan_secded_ecc";
    // Z3's XOR/parity solver discharges Hamming(39,32) SECDED across all 2^32 words + 39 bit flips.
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/prim_secded_hamming_39_32_enc.sv"),
        &format!("{dir}/prim_secded_hamming_39_32_dec.sv"),
        &format!("{dir}/secded_39_32_harness.sv"),
        "--top",
        "secded_39_32_harness",
        "--spec",
        &format!("{dir}/secded_39_32.vfc"),
        "--solver",
        "z3",
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "secded_39_32.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
    assert!(
        out.contains("NON-VACUOUS") && !out.contains("\nVACUOUS "),
        "expected non-vacuous invariants:\n{out}"
    );
}

#[test]
fn target_02_ibex_rvc_compressed_decoder() {
    let dir = "examples/30_ecc_rvc_arbiter_and_crypto_formal/02_ibex_rvc_decoder";
    let solver = preferred_solver();
    let (code, out) = run_vf(&[
        "contract",
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        &format!("{dir}/ibex_pkg.sv"),
        &format!("{dir}/ibex_compressed_decoder.sv"),
        "--top",
        "ibex_compressed_decoder",
        "--spec",
        &format!("{dir}/ibex_rvc.vfc"),
        "--solver",
        solver,
        "--depth",
        "6",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "ibex_rvc.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
    assert!(out.contains("REACHED"), "expected cover witnesses:\n{out}");
}

#[test]
fn target_03_pulp_common_cells_lzc_and_popcount() {
    let dir = "examples/30_ecc_rvc_arbiter_and_crypto_formal/03_pulp_lzc";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        "-I",
        &format!("{dir}/include"),
        "-D",
        "SYNTHESIS",
        "-G",
        "Width=16",
        &format!("{dir}/cc_pkg.sv"),
        &format!("{dir}/cc_lzc.sv"),
        "--top",
        "cc_lzc",
        "--spec",
        &format!("{dir}/cc_lzc_16.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "cc_lzc_16.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "contract",
        "-G",
        "InputWidth=16",
        &format!("{dir}/cc_popcount.sv"),
        "--top",
        "cc_popcount",
        "--spec",
        &format!("{dir}/cc_popcount_16.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "cc_popcount_16.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_04_verilog_axis_round_robin_arbiter() {
    let dir = "examples/30_ecc_rvc_arbiter_and_crypto_formal/04_verilog_axis_arbiter";
    let solver = preferred_solver();
    let (code, out) = run_vf(&[
        "contract",
        "-G",
        "ARB_TYPE_ROUND_ROBIN=1",
        &format!("{dir}/priority_encoder.v"),
        &format!("{dir}/arbiter.v"),
        "--top",
        "arbiter",
        "--spec",
        &format!("{dir}/arbiter_rr.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "arbiter_rr.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
    assert!(
        out.contains("cover_witness_grant_3"),
        "expected all 4 port grants covered:\n{out}"
    );
}

#[test]
fn target_05_secworks_chacha20_quarter_round() {
    let dir = "examples/30_ecc_rvc_arbiter_and_crypto_formal/05_secworks_chacha";
    let solver = preferred_solver();
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/chacha_qr.v"),
        "--top",
        "chacha_qr",
        "--spec",
        &format!("{dir}/chacha_qr.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "chacha_qr.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
    assert!(
        out.contains("cover_rfc7539_test_vector"),
        "expected RFC 7539 test vector reached:\n{out}"
    );
}
