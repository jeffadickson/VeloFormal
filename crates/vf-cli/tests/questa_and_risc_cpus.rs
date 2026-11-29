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

#[test]
fn target_01_questa_formal_axi_native_tcl_and_vfc_audit() {
    // Native Questa Formal .do script runs both KastnerRG/formal_axi 5-channel AXI4 FVIP & .vfc
    let (code, out) = run_vf(&[
        "tcl",
        "examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/run_formal.do",
    ]);
    assert_eq!(code, 0, "formal_axi run_formal.do failed:\n{out}");
    assert!(
        out.contains("PROVED") && out.contains("QuestaFormalAxiSub"),
        "{out}"
    );

    // 4-gate Anti-Cheating Trust Audit on axi4_sub.vfc
    let (code, out) = run_vf(&[
        "audit",
        "examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/axi4_sub_dut.sv",
        "--spec",
        "examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/axi4_sub.vfc",
    ]);
    assert_eq!(code, 0, "formal_axi .vfc audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");
}

#[test]
fn target_02_questa_expect_axi_sec_sva_bind_and_vfc_audit() {
    // Native IEEE 1800 SVA bind (ICCAD '24 axi-security/eXpect properties P_1..P_16)
    let (code, out) = run_vf(&[
        "prove",
        "examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/my_source.sv",
        "examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/expect_sva_bind.sv",
        "--top",
        "my_source",
    ]);
    assert_eq!(code, 0, "eXpect SVA bind prove failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");

    // VeloFormal .vfc contract with X-Check (`xfree`) + Vacuity + 4-gate Trust Audit
    let (code, out) = run_vf(&[
        "contract",
        "examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/my_source.sv",
        "--spec",
        "examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/expect_axi_sec.vfc",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "eXpect .vfc contract failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("REACHED")
            && out.contains("NON-VACUOUS")
            && out.contains("X-FREE"),
        "{out}"
    );

    let (code, out) = run_vf(&[
        "audit",
        "examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/my_source.sv",
        "--spec",
        "examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/expect_axi_sec.vfc",
    ]);
    assert_eq!(code, 0, "eXpect .vfc audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");
}

#[test]
fn target_03_yosyshq_nerv_riscv_cpu_rvfi_vfc_proves() {
    // Unbounded k=1 RV32I ISA proof (8 instructions + x0==0 + PC+4) + cycle-3 retirement covers
    // directly on unmodified 53 KB YosysHQ/nerv CPU (`nerv.sv`).
    let (code, out) = run_vf(&[
        "contract",
        "examples/26_questa_formal_and_risc_cpus/03_nerv_riscv_cpu/nerv.sv",
        "-D",
        "RISCV_FORMAL",
        "-D",
        "NERV_RVFI",
        "--spec",
        "examples/26_questa_formal_and_risc_cpus/03_nerv_riscv_cpu/nerv_rvfi.vfc",
        "--engine",
        "kind",
        "--depth",
        "4",
    ]);
    assert_eq!(code, 0, "YosysHQ/nerv .vfc proof failed:\n{out}");
    assert!(
        out.contains("PROVED")
            && out.contains("cover_retire_add")
            && out.contains("cover_retire_lui")
            && out.contains("cover_retire_addi")
            && !out.contains("FAIL"),
        "{out}"
    );
}

#[test]
fn target_04_lowrisc_ibex_opentitan_five_modules_vfc() {
    let dir = "examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv";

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

    let (code, out) = run_vf(&[
        "contract",
        &format!("{dir}/div.v"),
        "--no-formal",
        "--spec",
        &format!("{dir}/div.vfc"),
        "--vacuity",
    ]);
    assert_eq!(code, 0, "ZipCPU div .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");
}
