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
fn target_01_verilog_axis_register_and_broadcast() {
    let dir = "examples/29_crypto_streaming_and_sby_benchmarks/01_verilog_axis";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/axis_register.v"),
        "--top",
        "axis_register",
        "--spec",
        &format!("{dir}/axis_register.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axis_register.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/axis_broadcast.v"),
        "--top",
        "axis_broadcast",
        "--spec",
        &format!("{dir}/axis_broadcast.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "axis_broadcast.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_02_secworks_aes_sbox_and_inv_sbox() {
    let dir = "examples/29_crypto_streaming_and_sby_benchmarks/02_secworks_aes";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/aes_sbox.v"),
        "--top",
        "aes_sbox",
        "--spec",
        &format!("{dir}/aes_sbox.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "aes_sbox.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/aes_inv_sbox.v"),
        "--top",
        "aes_inv_sbox",
        "--spec",
        &format!("{dir}/aes_inv_sbox.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "aes_inv_sbox.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_03_opentitan_prim_fifo_sync_and_onehot() {
    let dir = "examples/29_crypto_streaming_and_sby_benchmarks/03_opentitan_fifo_and_onehot";
    let solver = preferred_solver();

    // 3a. OpenTitan `prim_fifo_sync`
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/prim_assert.sv"),
        &format!("{dir}/prim_util_pkg.sv"),
        &format!("{dir}/prim_fifo_sync_cnt.sv"),
        &format!("{dir}/prim_fifo_sync.sv"),
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        "--top",
        "prim_fifo_sync",
        "--no-formal",
        "--spec",
        &format!("{dir}/prim_fifo_sync.vfc"),
        "--solver",
        solver,
        "--depth",
        "15",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_fifo_sync.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 3b. OpenTitan `prim_onehot_enc`
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/prim_assert.sv"),
        &format!("{dir}/prim_util_pkg.sv"),
        &format!("{dir}/prim_onehot_enc.sv"),
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        "--top",
        "prim_onehot_enc",
        "--no-formal",
        "--spec",
        &format!("{dir}/prim_onehot_enc.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_onehot_enc.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 3c. OpenTitan `prim_onehot_check`
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/prim_assert.sv"),
        &format!("{dir}/prim_util_pkg.sv"),
        &format!("{dir}/prim_mubi_pkg.sv"),
        &format!("{dir}/prim_onehot_check.sv"),
        "-I",
        dir,
        "-D",
        "SYNTHESIS",
        "--top",
        "prim_onehot_check",
        "--no-formal",
        "--spec",
        &format!("{dir}/prim_onehot_check.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "prim_onehot_check.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_04_yosyshq_sby_official_puzzles_and_fifo() {
    let dir = "examples/29_crypto_streaming_and_sby_benchmarks/04_yosyshq_sby_official";

    let (code, out) = run_vf(&["sby", &format!("{dir}/puzzles/wolf_goat_cabbage.sby")]);
    assert_eq!(code, 0, "wolf_goat_cabbage.sby failed:\n{out}");
    assert!(out.contains("PASS"), "expected PASS:\n{out}");

    let (code, out) = run_vf(&["sby", &format!("{dir}/puzzles/pour_853_to_4.sby")]);
    assert_eq!(code, 0, "pour_853_to_4.sby failed:\n{out}");
    assert!(out.contains("PASS"), "expected PASS:\n{out}");

    let (code, out) = run_vf(&[
        "sby",
        &format!("{dir}/fifo/fifo.sby"),
        "basic",
        "cover",
        "bigtest",
    ]);
    assert_eq!(code, 0, "fifo.sby failed:\n{out}");
    assert!(out.contains("SBY [basic] PASS"), "expected basic PASS:\n{out}");
    assert!(out.contains("SBY [cover] PASS"), "expected cover PASS:\n{out}");
    assert!(out.contains("SBY [bigtest] PASS"), "expected bigtest PASS:\n{out}");
}
