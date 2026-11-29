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
fn target_01_opentitan_jaspergold_fpv_secded_and_arbiter() {
    let dir = "examples/27_industry_silicon_formal_benchmarks/01_opentitan_jaspergold_fpv";
    let solver = preferred_solver();

    // 1a. Native unmodified OpenTitan JasperGold FPV bind suite (`prim_secded_39_32_bind_fpv.sv`,
    //     7 real OpenTitan ECC assertions + 1 assume across all 39-bit codewords).
    if solver == "bitwuzla" {
        let (code, out) = run_vf(&[
            "prove",
            &format!("{dir}/prim_assert.sv"),
            &format!("{dir}/prim_secded_39_32_enc.sv"),
            &format!("{dir}/prim_secded_39_32_dec.sv"),
            &format!("{dir}/prim_secded_39_32_tb.sv"),
            &format!("{dir}/prim_secded_39_32_assert_fpv.sv"),
            &format!("{dir}/prim_secded_39_32_bind_fpv.sv"),
            "-I",
            dir,
            "-D",
            "FPV_ON",
            "--top",
            "prim_secded_39_32_tb",
            "--solver",
            solver,
            "--depth",
            "2",
        ]);
        assert_eq!(code, 0, "OpenTitan SECDED JasperGold FPV bind failed:\n{out}");
        assert!(out.contains("PROVED"), "{out}");

        // 1a-vfc. Non-invasive .vfc contract on unmodified prim_secded_39_32_tb.
        let (code, out) = run_vf(&[
            "contract",
            &format!("{dir}/prim_secded_39_32_enc.sv"),
            &format!("{dir}/prim_secded_39_32_dec.sv"),
            &format!("{dir}/prim_secded_39_32_tb.sv"),
            "--top",
            "prim_secded_39_32_tb",
            "--spec",
            &format!("{dir}/secded_39_32.vfc"),
            "--solver",
            solver,
            "--engine",
            "kind",
            "--depth",
            "2",
            "--vacuity",
        ]);
        assert_eq!(code, 0, "OpenTitan SECDED .vfc failed:\n{out}");
        assert!(
            out.contains("PROVED")
                && out.contains("cover_one_bit_corrected")
                && out.contains("cover_two_bit_detected")
                && out.contains("NON-VACUOUS")
                && !out.lines().any(|l| l.trim_start().starts_with("VACUOUS")),
            "{out}"
        );
    }

    // 1b. OpenTitan `prim_arbiter_ppc` (15 embedded OpenTitan SVA + .vfc round-robin contract).
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/prim_util_pkg.sv"),
        &format!("{dir}/prim_leading_one_ppc.sv"),
        &format!("{dir}/prim_arbiter_ppc.sv"),
        "-I",
        dir,
        "-G",
        "N=4",
        "--top",
        "prim_arbiter_ppc",
        "--spec",
        &format!("{dir}/prim_arbiter_ppc.vfc"),
        "--solver",
        solver,
        "--engine",
        "kind",
        "--depth",
        "5",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "OpenTitan prim_arbiter_ppc failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_gnt_port0_contention")
            && out.contains("cover_gnt_port3_contention")
            && out.contains("NON-VACUOUS"),
        "{out}"
    );
}

#[test]
fn target_02_yosyshq_picorv32_multicycle_riscv_cpu() {
    let dir = "examples/27_industry_silicon_formal_benchmarks/02_picorv32_riscv_formal";
    let solver = preferred_solver();

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/picorv32.v"),
        "-D",
        "RISCV_FORMAL",
        "--no-formal",
        "--top",
        "picorv32",
        "--spec",
        &format!("{dir}/picorv32_rvfi.vfc"),
        "--solver",
        solver,
        "--engine",
        "kind",
        "--depth",
        "10",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "YosysHQ/picorv32 .vfc failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_reach_instr_fetch")
            && out.contains("cover_reach_rvfi_retire")
            && out.contains("NON-VACUOUS")
            && !out.lines().any(|l| l.trim_start().starts_with("VACUOUS")),
        "{out}"
    );
}

#[test]
fn target_03_olofk_serv_bitserial_riscv_alu_and_top() {
    let dir = "examples/27_industry_silicon_formal_benchmarks/03_serv_bitserial_riscv";
    let solver = preferred_solver();

    // 3a. Exact 4-bit bit-serial ADD & SUB + full logic unit on `serv_alu.v`.
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/serv_alu.v"),
        "--top",
        "serv_alu",
        "--spec",
        &format!("{dir}/serv_alu.vfc"),
        "--solver",
        solver,
        "--engine",
        "kind",
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "olofk/serv serv_alu .vfc failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_reach_4bit_serial_add")
            && out.contains("cover_reach_4bit_serial_sub")
            && out.contains("NON-VACUOUS")
            && !out.lines().any(|l| l.trim_start().starts_with("VACUOUS")),
        "{out}"
    );

    // 3b. Full 11-file bit-serial RISC-V CPU (`serv_top`) unbounded PDR proof.
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/serv_aligner.v"),
        &format!("{dir}/serv_alu.v"),
        &format!("{dir}/serv_bufreg.v"),
        &format!("{dir}/serv_bufreg2.v"),
        &format!("{dir}/serv_compdec.v"),
        &format!("{dir}/serv_csr.v"),
        &format!("{dir}/serv_ctrl.v"),
        &format!("{dir}/serv_debug.v"),
        &format!("{dir}/serv_decode.v"),
        &format!("{dir}/serv_immdec.v"),
        &format!("{dir}/serv_mem_if.v"),
        &format!("{dir}/serv_rf_if.v"),
        &format!("{dir}/serv_state.v"),
        &format!("{dir}/serv_top.v"),
        "--top",
        "serv_top",
        "--spec",
        &format!("{dir}/serv_top.vfc"),
        "--solver",
        solver,
        "--engine",
        "pdr",
        "--depth",
        "6",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "olofk/serv serv_top .vfc failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_reach_ibus_fetch")
            && out.contains("cover_reach_rf_rreq")
            && out.contains("NON-VACUOUS")
            && !out.lines().any(|l| l.trim_start().starts_with("VACUOUS")),
        "{out}"
    );
}

#[test]
fn target_04_pulp_common_cells_lzc_gray_and_fifo() {
    let dir = "examples/27_industry_silicon_formal_benchmarks/04_pulp_common_cells";
    let inc = format!("{dir}/include");
    let solver = preferred_solver();

    // 4a. `cc_lzc` exact leading-zero count + 4-Gate Anti-Cheating Trust Audit.
    let (code, out) = run_vf(&[
        "audit",
        &format!("{dir}/cc_pkg.sv"),
        &format!("{dir}/cc_lzc.sv"),
        "-I",
        &inc,
        "-G",
        "Width=8",
        "--top",
        "cc_lzc",
        "--spec",
        &format!("{dir}/cc_lzc.vfc"),
    ]);
    assert_eq!(code, 0, "PULP cc_lzc audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");

    // 4b. 16-bit Gray codec exact bijection + Hamming-distance-1 adjacency.
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/cc_binary_to_gray.sv"),
        &format!("{dir}/cc_gray_to_binary.sv"),
        &format!("{dir}/gray_roundtrip.sv"),
        "--top",
        "gray_roundtrip",
        "--spec",
        &format!("{dir}/gray_codec.vfc"),
        "--solver",
        solver,
        "--engine",
        "kind",
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "PULP gray_codec .vfc failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_cov_mid_carry")
            && out.contains("cover_cov_wraparound")
            && !out.lines().any(|l| l.trim_start().starts_with("VACUOUS")),
        "{out}"
    );

    // 4c. `cc_fifo` (3 embedded PULP SVA + 4-entry arbitrary-data shadow scoreboard).
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/cc_pkg.sv"),
        &format!("{dir}/cc_fifo.sv"),
        "-I",
        &inc,
        "-G",
        "Depth=4",
        "-G",
        "DataWidth=8",
        "--top",
        "cc_fifo",
        "--spec",
        &format!("{dir}/cc_fifo.vfc"),
        "--solver",
        solver,
        "--engine",
        "auto",
        "--depth",
        "12",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "PULP cc_fifo .vfc failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_reach_full")
            && out.contains("cover_reach_push_pop")
            && out.contains("cover_reach_flush")
            && !out.lines().any(|l| l.trim_start().starts_with("VACUOUS")),
        "{out}"
    );
}

#[test]
fn target_05_wb2axip_axil2apb_bridge_and_xilinx_bughunt() {
    let dir = "examples/27_industry_silicon_formal_benchmarks/05_wb2axip_bridges_and_bughunt";
    let solver = preferred_solver();

    // 5a. Native SymbiYosys `axil2apb.sby` (`prf` k=17, `prfskd` k=15, `cvr` 4 covers).
    if solver == "bitwuzla" {
        let (code, out) = run_vf(&["sby", &format!("{dir}/axil2apb.sby")]);
        assert_eq!(code, 0, "wb2axip axil2apb.sby failed:\n{out}");
        assert!(
            out.contains("SBY [prf] PASS")
                && out.contains("SBY [prfskd] PASS")
                && out.contains("SBY [cvr] PASS"),
            "{out}"
        );
    }

    // 5a-vfc. Non-invasive .vfc contract on unmodified `axil2apb.v`.
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/axil2apb.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "axil2apb",
        "--no-formal",
        "--spec",
        &format!("{dir}/axil2apb.vfc"),
        "--solver",
        solver,
        "--engine",
        "kind",
        "--depth",
        "8",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "wb2axip axil2apb .vfc failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_apb_write_complete")
            && out.contains("cover_apb_read_complete")
            && out.contains("cover_axi_b_handshake")
            && out.contains("cover_axi_r_handshake")
            && !out.lines().any(|l| l.trim_start().starts_with("VACUOUS")),
        "{out}"
    );

    // 5b. Real Xilinx Vivado 2018.3 AXI4-Lite slave template bug hunt (`xlnxdemo.v`):
    //     MUST FAIL and pinpoint the protocol violation counterexample!
    let (code, out) = run_vf(&[
        "prove",
        &format!("{dir}/xlnxdemo.v"),
        &format!("{dir}/faxil_slave.v"),
        "--top",
        "xlnxdemo",
        "--solver",
        solver,
        "--depth",
        "15",
    ]);
    assert_ne!(code, 0, "xlnxdemo.v should FAIL and catch Xilinx Vivado AXI4-Lite bug:\n{out}");
    assert!(
        out.contains("FAIL") && out.contains("violated at cycle"),
        "{out}"
    );
}
