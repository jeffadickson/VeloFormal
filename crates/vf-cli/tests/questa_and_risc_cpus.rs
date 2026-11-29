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

fn bitwuzla_available() -> bool {
    vf_smt::solver::is_solver_available("bitwuzla")
}

#[test]
fn target_01_questa_formal_axi_native_tcl_and_vfc_audit() {
    let dir = "examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi";

    // Native Questa Formal .do script runs KastnerRG/formal_axi 5-channel AXI4 FVIP
    // against axi4_sub_dut + axi4_sub.vfc.
    let (code, out) = run_vf(&["tcl", &format!("{dir}/run_formal.do")]);
    assert_eq!(code, 0, "formal_axi run_formal.do failed:\n{out}");
    assert!(
        out.contains("PROVED") && out.contains("QuestaFormalAxiSub"),
        "{out}"
    );

    // Unmodified UCSD KastnerRG/formal_axi 5-channel AXI4 FVIP proving unmodified
    // Apache-2.0 ZipCPU/wb2axip demofull.v (`--no-formal` omits ZipCPU's own faxi_slave).
    let solver = if bitwuzla_available() { "bitwuzla" } else { "z3" };
    let (code, out) = run_vf(&[
        "prove",
        &format!("{dir}/pkg_axi_fvip.sv"),
        &format!("{dir}/demofull.v"),
        &format!("{dir}/axi_addr.v"),
        &format!("{dir}/skidbuffer.v"),
        &format!("{dir}/axi4_demofull_top.sv"),
        "-I",
        dir,
        "--top",
        "axi4_demofull_top",
        "--no-formal",
        "--solver",
        solver,
        "--depth",
        "10",
    ]);
    assert_eq!(code, 0, "formal_axi FVIP on demofull.v failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");

    // Non-invasive .vfc contract on unmodified ZipCPU/wb2axip demofull.v
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/demofull.v"),
        &format!("{dir}/axi_addr.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "demofull",
        "--no-formal",
        "--spec",
        &format!("{dir}/demofull.vfc"),
        "--solver",
        solver,
        "--vacuity",
    ]);
    assert_eq!(code, 0, "demofull .vfc contract failed:\n{out}");
    assert!(
        out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"),
        "{out}"
    );

    // 4-gate Anti-Cheating Trust Audit on axi4_sub.vfc
    let (code, out) = run_vf(&[
        "audit",
        &format!("{dir}/axi4_sub_dut.sv"),
        "--spec",
        &format!("{dir}/axi4_sub.vfc"),
    ]);
    assert_eq!(code, 0, "formal_axi .vfc audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");
}

#[test]
fn target_02_questa_expect_axi_sec_sva_bind_and_vfc_audit() {
    let dir = "examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec";

    // Native IEEE 1800 SVA bind (ICCAD '24 eXpect) on unmodified ZipCPU/wb2axip easyaxil.v!
    let (code, out) = run_vf(&[
        "prove",
        &format!("{dir}/easyaxil.v"),
        &format!("{dir}/skidbuffer.v"),
        &format!("{dir}/expect_easyaxil_bind.sv"),
        "--top",
        "easyaxil",
        "-G",
        "OPT_LOWPOWER=1",
        "--no-formal",
    ]);
    assert_eq!(code, 0, "eXpect SVA bind on easyaxil failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");

    // VeloFormal .vfc contract + X-Check + 100% mutation Trust Audit on unmodified easyaxil.v
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/easyaxil.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "easyaxil",
        "-G",
        "OPT_LOWPOWER=1",
        "--no-formal",
        "--spec",
        &format!("{dir}/expect_easyaxil.vfc"),
        "--vacuity",
    ]);
    assert_eq!(code, 0, "eXpect easyaxil .vfc failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("REACHED")
            && out.contains("NON-VACUOUS")
            && out.contains("X-FREE"),
        "{out}"
    );

    let (code, out) = run_vf(&[
        "audit",
        &format!("{dir}/easyaxil.v"),
        &format!("{dir}/skidbuffer.v"),
        "--top",
        "easyaxil",
        "-G",
        "OPT_LOWPOWER=1",
        "--no-formal",
        "--spec",
        &format!("{dir}/expect_easyaxil.vfc"),
    ]);
    assert_eq!(code, 0, "eXpect easyaxil audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");

    // Also verify reference my_source SVA bind + .vfc Trust Audit
    let (code, out) = run_vf(&[
        "prove",
        &format!("{dir}/my_source.sv"),
        &format!("{dir}/expect_sva_bind.sv"),
        "--top",
        "my_source",
    ]);
    assert_eq!(code, 0, "eXpect SVA bind prove failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");

    let (code, out) = run_vf(&[
        "audit",
        &format!("{dir}/my_source.sv"),
        "--spec",
        &format!("{dir}/expect_axi_sec.vfc"),
    ]);
    assert_eq!(code, 0, "eXpect .vfc audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");
}

#[test]
fn target_03_yosyshq_nerv_riscv_cpu_native_sby_and_full_rv32i_vfc() {
    let dir = "examples/26_questa_formal_and_risc_cpus/03_nerv_riscv_cpu";

    // Native upstream YosysHQ/riscv-formal imemcheck.sby (`smtbmc bitwuzla`, unbounded k=5)
    if bitwuzla_available() {
        let (code, out) = run_vf(&["sby", &format!("{dir}/imemcheck.sby")]);
        assert_eq!(code, 0, "nerv native imemcheck.sby failed:\n{out}");
        assert!(out.contains("SBY [default] PASS") && out.contains("PROVED"), "{out}");
    }

    // Complete 37-instruction RV32I base ISA unbounded proof (k=1) + 5 retirement covers
    // directly on unmodified 53 KB YosysHQ/nerv CPU (`nerv.sv`).
    let solver = if bitwuzla_available() { "bitwuzla" } else { "z3" };
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/nerv.sv"),
        "-D",
        "RISCV_FORMAL",
        "-D",
        "NERV_RVFI",
        "--spec",
        &format!("{dir}/nerv_rvfi.vfc"),
        "--solver",
        solver,
        "--engine",
        "kind",
        "--depth",
        "5",
    ]);
    assert_eq!(code, 0, "YosysHQ/nerv full RV32I .vfc proof failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_retire_add")
            && out.contains("cover_retire_jal")
            && out.contains("cover_retire_beq")
            && out.contains("cover_retire_sw")
            && out.contains("cover_retire_lw")
            && !out.contains("FAIL"),
        "{out}"
    );
}

#[test]
fn target_04_lowrisc_ibex_opentitan_full_core_and_five_modules_vfc() {
    let dir = "examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv";
    let solver = if bitwuzla_available() { "bitwuzla" } else { "z3" };

    // 4-top: FULL 20-file top-level OpenTitan `ibex_core` (unbounded k=1 + 21/21 non-vacuous + 3 covers!)
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/ibex_pkg.sv"),
        &format!("{dir}/ibex_cheriot_pkg.sv"),
        &format!("{dir}/ibex_alu.sv"),
        &format!("{dir}/ibex_compressed_decoder.sv"),
        &format!("{dir}/ibex_controller.sv"),
        &format!("{dir}/ibex_counter.sv"),
        &format!("{dir}/ibex_csr.sv"),
        &format!("{dir}/ibex_cs_registers.sv"),
        &format!("{dir}/ibex_decoder.sv"),
        &format!("{dir}/ibex_ex_block.sv"),
        &format!("{dir}/ibex_id_stage.sv"),
        &format!("{dir}/ibex_if_stage.sv"),
        &format!("{dir}/ibex_load_store_unit.sv"),
        &format!("{dir}/ibex_multdiv_slow.sv"),
        &format!("{dir}/ibex_multdiv_fast.sv"),
        &format!("{dir}/ibex_prefetch_buffer.sv"),
        &format!("{dir}/ibex_fetch_fifo.sv"),
        &format!("{dir}/ibex_wb_stage.sv"),
        &format!("{dir}/ibex_register_file_ff.sv"),
        &format!("{dir}/ibex_core.sv"),
        "-I",
        dir,
        "-G",
        "RV32M=0",
        "-G",
        "RV32ZC=0",
        "-D",
        "SYNTHESIS",
        "--top",
        "ibex_core",
        "--spec",
        &format!("{dir}/ibex_core.vfc"),
        "--solver",
        solver,
        "--engine",
        "kind",
        "--depth",
        "5",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "full 20-file ibex_core .vfc failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_core_fetch_gnt")
            && out.contains("cover_core_wb_add")
            && out.contains("cover_core_data_req")
            && out.contains("NON-VACUOUS")
            && !out.lines().any(|l| l.trim_start().starts_with("VACUOUS")),
        "{out}"
    );

    // 4-rvfi: FULL 20-file top-level OpenTitan `ibex_core` WITH `-D RVFI` (2D unpacked array
    // flattening for `rvfi_ext_stage_mhpmcounters`, unbounded k=1 + 9/9 non-vacuous + RVFI covers!)
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/ibex_pkg.sv"),
        &format!("{dir}/ibex_cheriot_pkg.sv"),
        &format!("{dir}/ibex_alu.sv"),
        &format!("{dir}/ibex_compressed_decoder.sv"),
        &format!("{dir}/ibex_controller.sv"),
        &format!("{dir}/ibex_counter.sv"),
        &format!("{dir}/ibex_csr.sv"),
        &format!("{dir}/ibex_cs_registers.sv"),
        &format!("{dir}/ibex_decoder.sv"),
        &format!("{dir}/ibex_ex_block.sv"),
        &format!("{dir}/ibex_id_stage.sv"),
        &format!("{dir}/ibex_if_stage.sv"),
        &format!("{dir}/ibex_load_store_unit.sv"),
        &format!("{dir}/ibex_multdiv_slow.sv"),
        &format!("{dir}/ibex_multdiv_fast.sv"),
        &format!("{dir}/ibex_prefetch_buffer.sv"),
        &format!("{dir}/ibex_fetch_fifo.sv"),
        &format!("{dir}/ibex_wb_stage.sv"),
        &format!("{dir}/ibex_register_file_ff.sv"),
        &format!("{dir}/ibex_core.sv"),
        "-I",
        dir,
        "-G",
        "RV32M=0",
        "-G",
        "RV32ZC=0",
        "-D",
        "SYNTHESIS",
        "-D",
        "RVFI",
        "--top",
        "ibex_core",
        "--spec",
        &format!("{dir}/ibex_core_rvfi.vfc"),
        "--solver",
        solver,
        "--engine",
        "kind",
        "--depth",
        "6",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "full 20-file ibex_core -D RVFI failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_rvfi_retire_any")
            && out.contains("cover_rvfi_retire_add")
            && out.contains("NON-VACUOUS")
            && !out.lines().any(|l| l.trim_start().starts_with("VACUOUS")),
        "{out}"
    );

    // 4a: ibex_alu.sv (885 LOC) — 14 RV32I ALU ops + 3 covers + vacuity
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/ibex_pkg.sv"),
        &format!("{dir}/ibex_alu.sv"),
        "-I",
        dir,
        "--top",
        "ibex_alu",
        "--spec",
        &format!("{dir}/ibex_alu.vfc"),
        "--engine",
        "kind",
        "--depth",
        "1",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "ibex_alu .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");

    // 4b: ibex_decoder.sv (1,290 LOC) — RV32I decode + immediates + system traps
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/ibex_pkg.sv"),
        &format!("{dir}/ibex_cheriot_pkg.sv"),
        &format!("{dir}/ibex_decoder.sv"),
        "-I",
        dir,
        "--top",
        "ibex_decoder",
        "--spec",
        &format!("{dir}/ibex_decoder.vfc"),
        "--engine",
        "kind",
        "--depth",
        "1",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "ibex_decoder .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");

    // 4c: ibex_compressed_decoder.sv (951 LOC) — RVC expansion + 9 OpenTitan prim_asserts
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/ibex_pkg.sv"),
        &format!("{dir}/ibex_compressed_decoder.sv"),
        "-I",
        dir,
        "-G",
        "RV32ZC=0",
        "--top",
        "ibex_compressed_decoder",
        "--spec",
        &format!("{dir}/ibex_compressed_decoder.vfc"),
        "--engine",
        "auto",
        "--depth",
        "2",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "ibex_compressed_decoder .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");

    // 4d: ibex_counter.sv — 4-gate Trust Audit (80% mutation score)
    let (code, out) = run_vf(&[
        "audit",
        &format!("{dir}/ibex_pkg.sv"),
        &format!("{dir}/ibex_counter.sv"),
        "-I",
        dir,
        "--top",
        "ibex_counter",
        "--spec",
        &format!("{dir}/ibex_counter.vfc"),
    ]);
    assert_eq!(code, 0, "ibex_counter audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");

    // 4e: ibex_csr.sv (-G ShadowCopy=1) — Fault-injection shadow complement Trust Audit (80% mutation)
    let (code, out) = run_vf(&[
        "audit",
        &format!("{dir}/ibex_csr.sv"),
        "-I",
        dir,
        "-G",
        "ShadowCopy=1",
        "--top",
        "ibex_csr",
        "--spec",
        &format!("{dir}/ibex_csr.vfc"),
    ]);
    assert_eq!(code, 0, "ibex_csr ShadowCopy=1 audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");
}

#[test]
fn target_05_zipcpu_risc_cpu_native_sby_and_vfc() {
    let dir = "examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu";
    let solver = if bitwuzla_available() { "bitwuzla" } else { "z3" };

    // Native ZipCPU CPU .sby proofs (div, icontrol, cpuops, dblfetch)
    for (sby, expected) in [
        ("div.sby", "SBY [prflp] PASS"),
        ("icontrol.sby", "SBY [cvr] PASS"),
        ("cpuops.sby", "SBY [prf] PASS"),
        ("dblfetch.sby", "SBY [cvr] PASS"),
    ] {
        let (code, out) = run_vf(&["sby", &format!("{dir}/{sby}")]);
        assert_eq!(code, 0, "ZipCPU {sby} failed:\n{out}");
        assert!(out.contains("SBY [prf] PASS") && out.contains(expected), "{out}");
    }

    // VeloFormal .vfc contracts + Trust Audit
    let (code, out) = run_vf(&[
        "audit",
        &format!("{dir}/icontrol.v"),
        "--no-formal",
        "--spec",
        &format!("{dir}/icontrol.vfc"),
    ]);
    assert_eq!(code, 0, "ZipCPU icontrol .vfc audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/cpuops.v"),
        &format!("{dir}/mpyop.v"),
        "--top",
        "cpuops",
        "--no-formal",
        "--spec",
        &format!("{dir}/cpuops.vfc"),
        "--vacuity",
    ]);
    assert_eq!(code, 0, "ZipCPU cpuops .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");

    // Full 32-bit white-box ghost proof (`f_bits_set` + all div.v invariants) with `--no-formal`
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/div.v"),
        "--no-formal",
        "--spec",
        &format!("{dir}/div.vfc"),
        "--solver",
        solver,
        "--vacuity",
    ]);
    assert_eq!(code, 0, "ZipCPU div white-box .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");

    // Exact Euclidean unsigned division proof (`o_quotient == saved_n / saved_d`) on `-G BW=8 -G LGBW=3`
    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/div.v"),
        "-G",
        "BW=8",
        "-G",
        "LGBW=3",
        "--no-formal",
        "--spec",
        &format!("{dir}/div_arith.vfc"),
        "--solver",
        solver,
        "--engine",
        "kind",
        "--depth",
        "12",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "ZipCPU div exact Euclidean arithmetic .vfc failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_complete_unsigned_div")
            && out.contains("NON-VACUOUS"),
        "{out}"
    );
}
