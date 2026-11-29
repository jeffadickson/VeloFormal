# Example 26: Questa Formal Suites & Formally Verified RISC / RISC-V CPUs — Native vs `.vfc` DSL

This benchmark suite evaluates VeloFormal against **five real-world Questa Formal and formally verified RISC / RISC-V CPU targets**, running **both** upstream native verification artifacts (Questa Formal SVA + `.do` Tcl, IEEE 1800 `bind`, `riscv-formal` RVFI with `bitwuzla`, SymbiYosys `.sby`) and **non-invasive, richly commented VeloFormal `.vfc` v1.0 contracts** with Vacuity, X-Check, and 4-Gate Anti-Cheating Trust Audits.

> **Upstream Attribution & Licensing**: Every upstream RTL and property file is copied **byte-for-byte verbatim** with its original copyright and license headers intact:
> - `01_questa_formal_axi`: UCSD [`KastnerRG/formal_axi`](https://github.com/KastnerRG/formal_axi) (Questa 5-channel AXI4 FVIP) + [`ZipCPU/wb2axip`](https://github.com/ZipCPU/wb2axip) `demofull.v`/`axi_addr.v`/`skidbuffer.v` (Apache 2.0)
> - `02_questa_expect_axi_sec`: ICCAD '24 [`axi-security/eXpect`](https://github.com/axi-security/eXpect) (Questa AXI4-Lite security SVA) + [`ZipCPU/wb2axip`](https://github.com/ZipCPU/wb2axip) `easyaxil.v`/`skidbuffer.v` (Apache 2.0)
> - `03_nerv_riscv_cpu`: [`YosysHQ/nerv`](https://github.com/YosysHQ/nerv) & [`YosysHQ/riscv-formal`](https://github.com/YosysHQ/riscv-formal) (ISC)
> - `04_ibex_opentitan_riscv`: [`lowRISC/ibex`](https://github.com/lowRISC/ibex) OpenTitan RISC-V core — full 20-file `ibex_core` (Apache 2.0)
> - `05_zipcpu_risc_cpu`: [`ZipCPU/zipcpu`](https://github.com/ZipCPU/zipcpu) formally verified RISC CPU (GPL v3)
>
> All `.vfc` contracts, harnesses, and documentation are part of VeloFormal (MIT).

## Benchmark Results Matrix

| # | Target | Upstream Source | Native SVA / Questa / `.sby` Result | VeloFormal `.vfc` DSL Result |
|---|---|---|---|---|
| 01 | [`01_questa_formal_axi`](01_questa_formal_axi/) | `KastnerRG/formal_axi` (9 SV files) + `ZipCPU/wb2axip` `demofull.v` (Apache 2.0) | `tcl run_formal.do`: **`PROVED` (unbounded)** across all 5 channels (AW/AR/W/R/B) on both `axi4_sub_dut` **and unmodified `ZipCPU/wb2axip` `demofull.v`** | `demofull.vfc`: **`PROVED` (PDR)**, 3/3 covers, 6/6 `NON-VACUOUS`; `axi4_sub.vfc`: **`PROVED` (k=1)**, **`AUDIT TRUSTWORTHY` (68.8% mutation)** |
| 02 | [`02_questa_expect_axi_sec`](02_questa_expect_axi_sec/) | `axi-security/eXpect` (ICCAD '24) + `ZipCPU/wb2axip` `easyaxil.v` (Apache 2.0) | `expect_easyaxil_bind.sv` & `expect_sva_bind.sv` (`bind`): **`PROVED` (k=1)** on unmodified **`easyaxil.v`** and `my_source` | `expect_easyaxil.vfc` (on unmodified `easyaxil.v`): **`PROVED` (k=1)**, 5/5 **`X-FREE`**, **`AUDIT TRUSTWORTHY` (100.0% mutation: 16/16 killed!)**; `expect_axi_sec.vfc`: **`AUDIT TRUSTWORTHY` (81.2%)** |
| 03 | [`03_nerv_riscv_cpu`](03_nerv_riscv_cpu/) | `YosysHQ/nerv` (53 KB RV32I+CSR+IRQ CPU) + `YosysHQ/riscv-formal` | Native `imemcheck.sby` (`smtbmc bitwuzla`): **`PASS — PROVED (unbounded, k=5)`** in 11.9s | `nerv_rvfi.vfc` (**complete 37-instruction RV32I base ISA** — ALU, imm, upper-imm, jumps, branches, loads, stores, alignment traps): **`PROVED` (unbounded, k=1)** in 8.7s + 5/5 covers (`ADD`/`JAL`/`BEQ`/`SW`/`LW`) |
| 04 | [`04_ibex_opentitan_riscv`](04_ibex_opentitan_riscv/) | `lowRISC/ibex` (OpenTitan silicon — full 20-file `ibex_core`, >10,000 LOC unmodified RTL) | Embedded OpenTitan `prim_assert` / `` `ASSERT_KNOWN `` SVA checks verified automatically alongside `.vfc` | **Full 20-file top-level `ibex_core.vfc`**: **`PROVED` (unbounded, k=1)** in 3.6s (15 RV32I writebacks, bus alignment, MuBi, crash-dump, reset, 21/21 `NON-VACUOUS`, 3/3 covers) + 5 unit contracts (`ibex_alu`, `ibex_decoder`, `ibex_compressed_decoder`, `ibex_counter` **80% audit**, `ibex_csr` `ShadowCopy=1` **80% audit**) |
| 05 | [`05_zipcpu_risc_cpu`](05_zipcpu_risc_cpu/) | `ZipCPU/zipcpu` (production RISC CPU + `bench/formal/*.sby`) | `div.sby` (`prf`+`prflp` k=3), `icontrol.sby` (k=1 + 4 covers), `cpuops.sby` (k=3), `dblfetch.sby` (k=5 + 2 covers) — **all `PASS`** | `icontrol.vfc`: **`AUDIT TRUSTWORTHY` (87.5%)**; `cpuops.vfc`: **`PROVED` (k=1)**; `div.vfc` (full white-box `f_bits_set` ghost): **`PROVED` (k=3)** (16/16 `NON-VACUOUS`); **`div_arith.vfc`** (`-G BW=8 -G LGBW=3`, exact Euclidean division `q == n / d`): **`PROVED` (k=3)** in 2.7s (goes **beyond** `div.v`'s own formal block!) |

## Evaluation: Native SVA / Questa / `.sby` vs `.vfc` v1.0 DSL

| Criterion | Native SVA / Questa / `.sby` | VeloFormal `.vfc` v1.0 Contract DSL | Verdict |
|---|---|---|---|
| **Spec Footprint & Boilerplate** | `formal_axi` spans ~33 KB / 9 SV files; `riscv-formal` uses a 780 KB generated `rvfi_macros.vh` + ~37 separate `.sby` harnesses; `icontrol.v` embeds ~190 lines of `` `ifdef FORMAL `` + `fwb_slave.v`. | Single readable, commented file per target (`demofull.vfc`: 48 LOC, `expect_easyaxil.vfc`: 83 LOC, full 37-op `nerv_rvfi.vfc`: 487 LOC, full 20-file `ibex_core.vfc`: 94 LOC, `div_arith.vfc`: 88 LOC) with **zero RTL edits**. | **`.vfc` wins decisively** (~4–10× less boilerplate). |
| **Induction & Solver Ergonomics** | `imemcheck.sby` proves unbounded at `k=5` in 11.9s with `bitwuzla` (timed out in Z3). | `.vfc` `operation ... after 1 cycles` and explicit inductive `ghost` loop invariants converge at **`k=1`–`k=3`**: all 37 RV32I ops on `nerv.sv` in 8.7s, full 20-file `ibex_core` in 3.6s, exact Euclidean division on `div.v` in 2.7s. | **`.vfc` wins** on structured ISA & datapath induction. |
| **Deep White-Box & Arithmetic Proofs** | `div.v`'s inline `` `ifdef FORMAL `` proves ghost bit-mask invariants (`f_bits_set`) but explicitly left division arithmetic unproved. | `.vfc` `ghost` + `update` proves **both** 100% of `div.v`'s white-box `f_bits_set` invariants (`div.vfc`) **and** exact Euclidean unsigned division `o_quotient == n / d` via the restoring-division loop invariant (`div_arith.vfc`). | **Tie / `.vfc` wins** for arithmetic loop invariants; **Native SVA** still wins for complex regular-expression sequences (`[*0:N]`, `##[0:MAX_STALL]` in `formal_axi`) and drop-in VIP reuse (`fwb_master.v`, `ffetch.v`). |
| **Anti-Cheating Sign-Off** | Traditional `.sby`/SVA only checks safety (can pass vacuously or miss uncovered logic cones). | Built-in `--vacuity`, `xfree` (4-state X-Check), and 4-gate `audit` — caught our own initial `reset`/`first_cycle` deadlock and a weak 25% `easyaxil` spec (raising it to **100.0% mutation score: 16/16 killed**). | **`.vfc` wins decisively**. |

## Running the Benchmarks

```bash
# 01: KastnerRG/formal_axi + unmodified ZipCPU/wb2axip demofull.v
veloformal tcl examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/run_formal.do
veloformal contract examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/demofull.v \
    examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/axi_addr.v \
    examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/skidbuffer.v \
    --top demofull --no-formal --spec examples/26_questa_formal_and_risc_cpus/01_questa_formal_axi/demofull.vfc --solver bitwuzla --vacuity

# 02: axi-security/eXpect + unmodified ZipCPU/wb2axip easyaxil.v (100% mutation audit + X-Check)
veloformal prove examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/easyaxil.v \
    examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/skidbuffer.v \
    examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/expect_easyaxil_bind.sv \
    --top easyaxil -G OPT_LOWPOWER=1 --no-formal
veloformal audit examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/easyaxil.v \
    examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/skidbuffer.v \
    --top easyaxil -G OPT_LOWPOWER=1 --no-formal \
    --spec examples/26_questa_formal_and_risc_cpus/02_questa_expect_axi_sec/expect_easyaxil.vfc

# 03: YosysHQ/nerv — native riscv-formal imemcheck.sby (Bitwuzla) + complete 37-op RV32I .vfc
veloformal sby examples/26_questa_formal_and_risc_cpus/03_nerv_riscv_cpu/imemcheck.sby
veloformal contract examples/26_questa_formal_and_risc_cpus/03_nerv_riscv_cpu/nerv.sv \
    -D RISCV_FORMAL -D NERV_RVFI --spec examples/26_questa_formal_and_risc_cpus/03_nerv_riscv_cpu/nerv_rvfi.vfc \
    --solver bitwuzla --engine kind --depth 5

# 04: lowRISC/ibex — full 20-file top-level OpenTitan ibex_core + 5 unit modules
D=examples/26_questa_formal_and_risc_cpus/04_ibex_opentitan_riscv
veloformal contract $D/ibex_pkg.sv $D/ibex_cheriot_pkg.sv $D/ibex_alu.sv \
    $D/ibex_compressed_decoder.sv $D/ibex_controller.sv $D/ibex_counter.sv \
    $D/ibex_csr.sv $D/ibex_cs_registers.sv $D/ibex_decoder.sv $D/ibex_ex_block.sv \
    $D/ibex_id_stage.sv $D/ibex_if_stage.sv $D/ibex_load_store_unit.sv \
    $D/ibex_multdiv_slow.sv $D/ibex_multdiv_fast.sv $D/ibex_prefetch_buffer.sv \
    $D/ibex_fetch_fifo.sv $D/ibex_wb_stage.sv $D/ibex_register_file_ff.sv $D/ibex_core.sv \
    -I $D -G RV32M=0 -G RV32ZC=0 -D SYNTHESIS --top ibex_core \
    --spec $D/ibex_core.vfc --solver bitwuzla --engine kind --depth 5 --vacuity

# 05: ZipCPU/zipcpu — 4 native .sby proofs + white-box div.vfc + exact Euclidean division div_arith.vfc
veloformal sby examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/div.sby
veloformal contract examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/div.v --no-formal \
    --spec examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/div.vfc --solver bitwuzla --vacuity
veloformal contract examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/div.v -G BW=8 -G LGBW=3 --no-formal \
    --spec examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/div_arith.vfc --solver bitwuzla --engine kind --depth 12 --vacuity
```
