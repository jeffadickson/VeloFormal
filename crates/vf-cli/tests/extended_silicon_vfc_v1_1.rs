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
fn target_01_bedrock_rtl_native_and_vfc_v1_1() {
    let dir = "examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl";
    let macros = format!("{dir}/macros");
    let solver = preferred_solver();

    // 1a. Native `-D BR_ASSERT_ON` unbounded proof of `br_counter`
    let (code, out) = run_vf(&[
        "prove",
        &format!("{dir}/br_math_pkg.sv"),
        &format!("{dir}/br_misc_unused.sv"),
        &format!("{dir}/br_counter.sv"),
        "-I",
        &macros,
        "-D",
        "BR_ASSERT_ON",
        "-G",
        "MaxValue=7",
        "--top",
        "br_counter",
        "--solver",
        solver,
        "--depth",
        "15",
    ]);
    assert_eq!(code, 0, "br_counter native prove failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 1b. `.vfc` v1.1 contract for `br_counter` (`initstate`, `let`, `zext`)
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/br_math_pkg.sv"),
        &format!("{dir}/br_misc_unused.sv"),
        &format!("{dir}/br_counter.sv"),
        "-I",
        &macros,
        "-G",
        "MaxValue=7",
        "-G",
        "MaxChange=3",
        "--top",
        "br_counter",
        "--spec",
        &format!("{dir}/br_counter.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "br_counter.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
    assert!(!out.contains("VACUOUS\n"), "unexpected vacuity:\n{out}");

    // 1c. `.vfc` v1.1 contract for `br_flow_reg_fwd` (with `ensure ... on pop_fire:`!)
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/br_math_pkg.sv"),
        &format!("{dir}/br_misc_unused.sv"),
        &format!("{dir}/br_flow_checks_valid_data_intg.sv"),
        &format!("{dir}/br_flow_checks_valid_data_impl.sv"),
        &format!("{dir}/br_flow_reg_fwd.sv"),
        "-I",
        &macros,
        "-G",
        "Width=8",
        "--top",
        "br_flow_reg_fwd",
        "--spec",
        &format!("{dir}/br_flow_reg_fwd.vfc"),
        "--solver",
        solver,
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "br_flow_reg_fwd.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 1d. 4-Gate Anti-Cheating Trust Audit on `br_flow_reg_fwd.vfc`
    let (code, out) = run_vf(&[
        "audit",
        &format!("{dir}/br_math_pkg.sv"),
        &format!("{dir}/br_misc_unused.sv"),
        &format!("{dir}/br_flow_checks_valid_data_intg.sv"),
        &format!("{dir}/br_flow_checks_valid_data_impl.sv"),
        &format!("{dir}/br_flow_reg_fwd.sv"),
        "-I",
        &macros,
        "-G",
        "Width=8",
        "--top",
        "br_flow_reg_fwd",
        "--spec",
        &format!("{dir}/br_flow_reg_fwd.vfc"),
        "--solver",
        solver,
        "--depth",
        "6",
        "--max-mutants",
        "4",
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "br_flow_reg_fwd audit failed:\n{out}");
    assert!(
        out.contains("\"trustworthy\": true"),
        "expected trustworthy audit:\n{out}"
    );
}

#[test]
fn target_02_wbuart32_native_sby_and_vfc_v1_1() {
    let dir = "examples/28_extended_silicon_and_vfc_v1_1/02_wbuart32_uart";
    let solver = preferred_solver();

    // 2a. Native unmodified `ufifo.sby` (`prf` + `cvr`)
    let (code, out) = run_vf(&["sby", &format!("{dir}/bench/formal/ufifo.sby"), "prf", "cvr"]);
    assert_eq!(code, 0, "ufifo.sby failed:\n{out}");
    assert!(out.contains("SBY [prf] PASS"), "expected prf PASS:\n{out}");
    assert!(out.contains("SBY [cvr] PASS"), "expected cvr PASS:\n{out}");

    // 2b. Native unmodified `txuartlite.sby` (`prf` + `cvr`, exercises boolector->bitwuzla mapping)
    if solver == "bitwuzla" {
        let (code, out) = run_vf(&[
            "sby",
            &format!("{dir}/bench/formal/txuartlite.sby"),
            "prf",
            "cvr",
        ]);
        assert_eq!(code, 0, "txuartlite.sby failed:\n{out}");
        assert!(out.contains("SBY [prf] PASS"), "expected prf PASS:\n{out}");
        assert!(out.contains("SBY [cvr] PASS"), "expected cvr PASS:\n{out}");
    }

    // 2c. `.vfc` v1.1 contract for `ufifo.v` (`--no-formal`, `initstate`, `let`, `zext`, `lemma`)
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/rtl/ufifo.v"),
        "--top",
        "ufifo",
        "--no-formal",
        "--spec",
        &format!("{dir}/ufifo.vfc"),
        "--solver",
        solver,
        "--depth",
        "20",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "ufifo.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_03_cv32e40p_riscv_popcnt_ff_one_and_alu() {
    let dir = "examples/28_extended_silicon_and_vfc_v1_1/03_cv32e40p_riscv";
    let solver = preferred_solver();

    // 3a. `cv32e40p_popcnt` (`.vfc` v1.1 `forall i in 0..32` + 4-Gate Trust Audit)
    let (code, out) = run_vf(&[
        "audit",
        &format!("{dir}/cv32e40p_popcnt.sv"),
        "--top",
        "cv32e40p_popcnt",
        "--spec",
        &format!("{dir}/cv32e40p_popcnt.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--max-mutants",
        "4",
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "cv32e40p_popcnt audit failed:\n{out}");
    assert!(
        out.contains("\"trustworthy\": true"),
        "expected trustworthy audit:\n{out}"
    );
    assert!(
        out.contains("\"mutation_score_pct\": 100.0"),
        "expected 100% mutation score:\n{out}"
    );

    // 3b. `cv32e40p_ff_one` (complete 32-bit Find-First-One spec via `forall i in 0..32`)
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/cv32e40p_ff_one.sv"),
        "--top",
        "cv32e40p_ff_one",
        "--spec",
        &format!("{dir}/cv32e40p_ff_one.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "cv32e40p_ff_one.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");

    // 3c. Full 5-file `cv32e40p_alu` hierarchy (`$high` static query folding + `.vfc` v1.1 `>>>`, `zext`, `{4{1'b1}}`)
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/cv32e40p_pkg.sv"),
        &format!("{dir}/cv32e40p_ff_one.sv"),
        &format!("{dir}/cv32e40p_popcnt.sv"),
        &format!("{dir}/cv32e40p_alu_div.sv"),
        &format!("{dir}/cv32e40p_alu.sv"),
        "--top",
        "cv32e40p_alu",
        "--no-formal",
        "--spec",
        &format!("{dir}/cv32e40p_alu.vfc"),
        "--solver",
        solver,
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "cv32e40p_alu.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}

#[test]
fn target_04_vfc_v1_1_zipcpu_div_exact_arith() {
    let dir = "examples/28_extended_silicon_and_vfc_v1_1/04_vfc_v1_1_variable_latency_div";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/div.v"),
        "-G",
        "BW=8",
        "-G",
        "LGBW=3",
        "--top",
        "div",
        "--no-formal",
        "--spec",
        &format!("{dir}/div_v1_1.vfc"),
        "--solver",
        solver,
        "--depth",
        "15",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "div_v1_1.vfc failed:\n{out}");
    assert!(out.contains("PROVED"), "expected PROVED:\n{out}");
}
