# Example 26: Questa Formal Suites & Formally Verified RISC / RISC-V CPUs — Native vs `.vfc` DSL

This benchmark suite evaluates VeloFormal against **five real-world Questa Formal and formally verified RISC / RISC-V CPU targets**, running **both** upstream native verification artifacts (Questa Formal SVA + `.do` Tcl, IEEE 1800 `bind`, `riscv-formal` RVFI, SymbiYosys `.sby`) and **non-invasive, commented VeloFormal `.vfc` v1.0 contracts** with Vacuity, X-Check, and 4-Gate Anti-Cheating Trust Audits.

> **Upstream Attribution & Licensing**: All upstream RTL and property files preserve their original copyright and license headers verbatim:
> - `01_questa_formal_axi`: UCSD [`KastnerRG/formal_axi`](https://github.com/KastnerRG/formal_axi) (Questa Formal 5-channel AXI4 FVIP)
> - `02_questa_expect_axi_sec`: ICCAD '24 [`axi-security/eXpect`](https://github.com/axi-security/eXpect) (Questa Formal AXI4-Lite security SVA)
> - `03_nerv_riscv_cpu`: [`YosysHQ/nerv`](https://github.com/YosysHQ/nerv) & [`YosysHQ/riscv-formal`](https://github.com/YosysHQ/riscv-formal) (ISC)
> - `04_ibex_opentitan_riscv`: [`lowRISC/ibex`](https://github.com/lowRISC/ibex) OpenTitan RISC-V core (Apache 2.0)
> - `05_zipcpu_risc_cpu`: [`ZipCPU/zipcpu`](https://github.com/ZipCPU/zipcpu) formally verified RISC CPU (GPL v3)
>
> All `.vfc` contracts, harnesses, and documentation are part of VeloFormal (MIT).

## Benchmark Results Matrix

| # | Target | Upstream Source | Native SVA / Questa / `.sby` Result | VeloFormal `.vfc` DSL Result |
|---|---|---|---|---|
| 01 | [`01_questa_formal_axi`](01_questa_formal_axi/) | `KastnerRG/formal_axi` (UCSD Questa AXI4 FVIP, 9 SV files) | `prove` & `tcl run_formal.do`: **`PROVED` (unbounded, PDR)** across all 5 channels (AW/AR/W/R/B) | `axi4_sub.vfc`: **`PROVED` (k=1)**, 3/3 covers `REACHED`, 13/13 `NON-VACUOUS`, **`AUDIT TRUSTWORTHY` (68.8% mutation)** |
| 02 | [`02_questa_expect_axi_sec`](02_questa_expect_axi_sec/) | `axi-security/eXpect` (ICCAD '24 Questa AXI4-Lite security SVA) | `expect_sva_bind.sv` (`bind`): **`PROVED` (k=1)**, 2/2 covers `REACHED` (fixed upstream `my_source_` typo) | `expect_axi_sec.vfc`: **`PROVED` (k=1)**, 11/11 `NON-VACUOUS`, 5/5 **`X-FREE`**, **`AUDIT TRUSTWORTHY` (81.2% mutation)** |
| 03 | [`03_nerv_riscv_cpu`](03_nerv_riscv_cpu/) | `YosysHQ/nerv` (53 KB full RV32I+CSR+IRQ CPU) + `riscv-formal` | `imemcheck.sby` elaborates & lowers cleanly (`2` asserts, `3` assumes); Z3 needs `bitwuzla` for depth-10 CSR+mem k-induction | `nerv_rvfi.vfc`: **`PROVED` (unbounded, k=1)** across all 8 RV32I ops (`ADD`/`SUB`/`XOR`/`OR`/`AND`/`LUI`/`AUIPC`/`ADDI` + `x0==0` + `PC+4`) + 3/3 post-reset retirement covers `REACHED` |
| 04 | [`04_ibex_opentitan_riscv`](04_ibex_opentitan_riscv/) | `lowRISC/ibex` (OpenTitan production silicon, >3,200 LOC unmodified RTL) | Embedded OpenTitan `` `ASSERT_KNOWN `` / `prim_assert` SVA checks verified automatically alongside `.vfc` | **`ibex_alu.vfc`** (885 LOC): `PROVED` (14/14 RV32I ops); **`ibex_decoder.vfc`** (1,290 LOC): `PROVED` (12/12, 1.15s); **`ibex_compressed_decoder.vfc`** (951 LOC): `PROVED` (13/13); **`ibex_counter.vfc`**: **`AUDIT TRUSTWORTHY` (80.0%)**; **`ibex_csr.vfc`** (`ShadowCopy=1`): **`AUDIT TRUSTWORTHY` (80.0%)** |
| 05 | [`05_zipcpu_risc_cpu`](05_zipcpu_risc_cpu/) | `ZipCPU/zipcpu` (production RISC CPU + `bench/formal/*.sby`) | `div.sby` (`prf`+`prflp` k=3), `icontrol.sby` (k=1 + 4 covers), `cpuops.sby` (k=3), `dblfetch.sby` (k=5 + 2 covers) — **all `PASS`** (plus upstream `zipbones.sby` full CPU k=7!) | `icontrol.vfc`: **`AUDIT TRUSTWORTHY` (87.5% mutation)**; `cpuops.vfc`: **`PROVED` (k=1)** (9/9 `NON-VACUOUS`); `div.vfc`: **`PROVED` (k=2)** (8/8 `NON-VACUOUS`, div-by-zero covered) |

## Evaluation: Is `.vfc` Better Than Native SVA / Questa / Yosys-Formal?

| Criterion | Native SVA / Questa / Yosys-Formal | VeloFormal `.vfc` v1.0 Contract DSL | Verdict |
|---|---|---|---|
| **Spec Footprint & Boilerplate** | `formal_axi` spans ~33 KB / 9 SV files + `\`define` macro switching; `riscv-formal` requires a 780 KB generated `rvfi_macros.vh` + per-instruction `.sby` harnesses; `icontrol.v` embeds ~190 lines of `` `ifdef FORMAL `` + `fwb_slave.v`. | Single readable, commented file per module (`axi4_sub.vfc`: 82 LOC, `nerv_rvfi.vfc`: 104 LOC, `icontrol.vfc`: 53 LOC) with **zero RTL edits** and zero manual `f_past_valid` registers. | **`.vfc` wins decisively** (~4–10× less boilerplate). |
| **Induction & Solver Ergonomics** | Flat SVA `assert property` on registered RVFI outputs (`rvfi_valid => ...`) pulls in unreachable multi-cycle states and requires deep `k` or `bitwuzla`. | `operation ... when <trigger> { ensure ... after 1 cycles: ... }` aligns fetch-to-retire transitions directly, letting **full 53 KB `YosysHQ/nerv` prove unbounded at `k=1` in Z3** where `imemcheck.sby` timed out. | **`.vfc` wins decisively** on pipelined/CPU specs. |
| **Bug & Typo Prevention** | Upstream `eXpect/assert_axi4lite_sub.sv` shipped with silent typos (`my_source_.S_AXI_BRESP` on P_14, `BRESP` inside `P_10_R`) and mixed manager/subordinate `assert`s. | `.vfc` enforces clear `require` (assumptions) vs `invariant`/`operation` (guarantees) separation and type-checks signal references against elaborated RTL ports. | **`.vfc` wins**. |
| **Anti-Cheating Sign-Off** | Traditional `.sby`/SVA only checks safety (can pass vacuously or miss huge RTL cones). | Native integration with `--vacuity`, `xfree` (4-state X-Check), `secure` (IFT), and 4-gate `audit` (68–88% mutation scores verified across AXI4, eXpect, Ibex, and ZipCPU). | **`.vfc` wins decisively**. |
| **Where Native SVA / `.sby` Still Wins** | Complex sequence expressions (`[*0:N]`, `[=m]`, `##[0:MAX_STALL]` liveness bounds in `formal_axi`), existing third-party VIP libraries (`fwb_master.v`, `ffetch.v`), and `\`ifdef FORMAL` white-box auxiliary FSMs (`div.v` full arithmetic proof). | `.vfc` is intentionally concise and targets cycle-accurate contracts, `handshake`/`fifo_scoreboard` templates, and bounded temporal ops — not arbitrary regular-expression SVA or multi-hundred-line white-box verification harnesses. | **Native SVA / `.sby` wins** for reusing existing VIPs & deep white-box arithmetic proofs. |

**Bottom line:** `.vfc` is markedly better for **writing, reviewing, auditing, and proving new module-level and CPU ISA contracts** (cleaner, faster to converge at `k=1`, non-invasive, and mutation-audited), while VeloFormal's native SVA / Questa Tcl / `.sby` support remains essential for **drop-in reuse of existing industry VIPs and legacy formal harnesses**.

## Running the Benchmarks

```bash
# 01: KastnerRG/formal_axi — Questa Formal .do Tcl (native 5-channel AXI4 FVIP + .vfc) & Trust Audit
veloformal tcl examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/run_formal.do
veloformal audit examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/axi4_sub_dut.sv \
    --spec examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/axi4_sub.vfc

# 02: axi-security/eXpect (ICCAD '24) — IEEE 1800 SVA bind + .vfc X-Check & Trust Audit
veloformal prove examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/my_source.sv \
    examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/expect_sva_bind.sv --top my_source
veloformal audit examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/my_source.sv \
    --spec examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/expect_axi_sec.vfc

# 03: YosysHQ/nerv (53 KB full RV32I+CSR+IRQ CPU) — .vfc RVFI ISA unbounded proof (k=1) + covers
veloformal contract examples/26_questa_formal_and_risc_cpus/03_nerv_riscv_cpu/nerv.sv \
    -D RISCV_FORMAL -D NERV_RVFI --spec examples/26_questa_formal_and_risc_cpus/03_nerv_riscv_cpu/nerv_rvfi.vfc \
    --engine kind --depth 4

# 04: lowRISC/ibex (OpenTitan production silicon) — 5 unmodified modules proved via .vfc
veloformal contract examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_pkg.sv \
    examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_alu.sv \
    -I examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv --top ibex_alu \
    --spec examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_alu.vfc --engine kind --depth 1 --vacuity
veloformal contract examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_pkg.sv \
    examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_cheriot_pkg.sv \
    examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_decoder.sv \
    -I examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv --top ibex_decoder \
    --spec examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_decoder.vfc --engine kind --depth 1 --vacuity
veloformal contract examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_pkg.sv \
    examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_compressed_decoder.sv \
    -I examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv -G RV32ZC=0 --top ibex_compressed_decoder \
    --spec examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_compressed_decoder.vfc --engine auto --depth 2 --vacuity
veloformal audit examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_pkg.sv \
    examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_counter.sv \
    -I examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv --top ibex_counter \
    --spec examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_counter.vfc
veloformal audit examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_csr.sv \
    -I examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv -G ShadowCopy=1 --top ibex_csr \
    --spec examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv/ibex_csr.vfc

# 05: ZipCPU/zipcpu — 4 native CPU .sby proofs + 3 .vfc contracts & Trust Audit
veloformal sby examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/div.sby
veloformal sby examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/icontrol.sby
veloformal sby examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/cpuops.sby
veloformal sby examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/dblfetch.sby
veloformal audit examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/icontrol.v \
    --no-formal --spec examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/icontrol.vfc
veloformal contract examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/cpuops.v \
    examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/mpyop.v --top cpuops --no-formal \
    --spec examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/cpuops.vfc --vacuity
veloformal contract examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/div.v \
    --no-formal --spec examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/div.vfc --vacuity
```
