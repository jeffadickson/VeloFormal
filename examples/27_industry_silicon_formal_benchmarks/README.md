# Example 27: Industry Silicon Formal Benchmarks — OpenTitan JasperGold FPV, PicoRV32, SERV, PULP `common_cells`, & AXI/APB Bridges + Xilinx Bug Hunt

This suite benchmarks VeloFormal against **five additional production open-source hardware repositories** spanning Cadence JasperGold FPV suites, multi-cycle & bit-serial RISC-V CPUs, ETH Zurich / OpenHW industry IP primitives, protocol bridges, and real-world silicon bug hunting.

> **Upstream Attribution & Licensing (Zero Upstream RTL Edits)**: Every upstream RTL, FPV VIP, bind, and header file is copied **byte-for-byte verbatim** with original copyright and license headers preserved:
> - `01_opentitan_jaspergold_fpv`: [`lowRISC/opentitan`](https://github.com/lowRISC/opentitan) (Apache 2.0) — Hsiao (39,32) SECDED ECC JasperGold FPV suite (`prim_secded_39_32_tb` + `prim_secded_39_32_assert_fpv` + `prim_secded_39_32_bind_fpv`) and `prim_arbiter_ppc` parallel-prefix round-robin arbiter
> - `02_picorv32_riscv_formal`: [`YosysHQ/picorv32`](https://github.com/YosysHQ/picorv32) (ISC) — 3,040-LOC multi-cycle FSM RV32I CPU (`picorv32.v`)
> - `03_serv_bitserial_riscv`: [`olofk/serv`](https://github.com/olofk/serv) (ISC) — award-winning world's smallest bit-serial RISC-V CPU (`serv_*.v`)
> - `04_pulp_common_cells`: ETH Zurich / OpenHW [`pulp-platform/common_cells`](https://github.com/pulp-platform/common_cells) (Solderpad Hardware License 0.51) — `cc_lzc`, `cc_binary_to_gray`, `cc_gray_to_binary`, `cc_fifo`
> - `05_wb2axip_bridges_and_bughunt`: [`ZipCPU/wb2axip`](https://github.com/ZipCPU/wb2axip) (Apache 2.0) — production AXI4-Lite to AMBA APB bridge (`axil2apb.v`) + Xilinx Vivado 2018.3 official AXI4-Lite slave template (`xlnxdemo.v`)
>
> All `.vfc` contracts, harnesses, and documentation are part of VeloFormal (MIT).

## Benchmark Results Matrix

| # | Target | Upstream Source | Native JasperGold FPV / `.sby` / SVA Result | VeloFormal `.vfc` DSL Result |
|---|---|---|---|---|
| 01 | [`01_opentitan_jaspergold_fpv`](01_opentitan_jaspergold_fpv/) | `lowRISC/opentitan` (Apache 2.0) | Native JasperGold FPV `bind` (`prim_secded_39_32_bind_fpv.sv`, 7 asserts + 1 assume): **`PROVED (unbounded)`** in 12.2s | `secded_39_32.vfc`: **`PROVED (unbounded)`** in 7.4s (7/7 `NON-VACUOUS`, 3/3 covers); `prim_arbiter_ppc.vfc` (+ 15 embedded OpenTitan SVA): **`PROVED (k=1)`** in 0.15s (4/4 contention covers) |
| 02 | [`02_picorv32_riscv_formal`](02_picorv32_riscv_formal/) | `YosysHQ/picorv32` (3,040 LOC, 181 FFs, 3 FSMs, ISC) | — | `picorv32_rvfi.vfc` (`-D RISCV_FORMAL`): **`PROVED (unbounded, k=1)`** in 0.50s (RVFI constants, `x0 == 0`, bus read alignment/strobe, reset safety, 4/4 `NON-VACUOUS`, instruction fetch @ cycle 3 & RVFI retirement @ cycle 8) |
| 03 | [`03_serv_bitserial_riscv`](03_serv_bitserial_riscv/) | `olofk/serv` (11 RTL files, 1-bit bit-serial RISC-V CPU, ISC) | — | `serv_alu.vfc` (exact 4-bit serial ADD & SUB via ghost shift accumulators + XOR/OR/AND/SLT + carry chain): **`PROVED (k=1)`** in 0.16s (15/15 `NON-VACUOUS`, 4/4 covers); full 11-file `serv_top.vfc`: **`PROVED (PDR)`** in 0.34s (2/2 covers) |
| 04 | [`04_pulp_common_cells`](04_pulp_common_cells/) | `pulp-platform/common_cells` (ETH Zurich / OpenHW, SHL 0.51) | Embedded PULP `ASSERT_INIT` / `full_write` / `empty_read` SVA verified alongside `.vfc` | `cc_lzc.vfc`: **`PROVED (PDR)`** in 0.13s + **`AUDIT TRUSTWORTHY`**; `gray_codec.vfc` (16-bit exact bijection + Hamming-1 adjacency): **`PROVED (PDR)`** in 0.46s (3/3 covers); `cc_fifo.vfc` (3 SVA + 4-entry arbitrary-data shadow scoreboard): **`PROVED (PDR)`** in 6.4s (9/9 `NON-VACUOUS`, 3/3 covers) |
| 05 | [`05_wb2axip_bridges_and_bughunt`](05_wb2axip_bridges_and_bughunt/) | `ZipCPU/wb2axip` (Apache 2.0) + Xilinx Vivado `xlnxdemo.v` | Native `axil2apb.sby` (`smtbmc bitwuzla`): **`prf` `PROVED (k=17)`**, **`prfskd` `PROVED (k=15)`**, **`cvr` 4/4 covers `PASS`** (11.6s). Native `xlnxdemo.v` + `faxil_slave.v`: **catches real Xilinx Vivado AXI4-Lite bug (`FAIL` @ cycle 6 in 1.5s!)** | `axil2apb.vfc` (AMBA APB SETUP→ACCESS stability + AXI4-Lite B/R backpressure): **`PROVED (k=1)`** in 0.3s (6/6 `NON-VACUOUS`, 4/4 covers) |

## Running the Benchmarks

```bash
# 01: OpenTitan JasperGold FPV (SECDED 39/32 native bind + .vfc, prim_arbiter_ppc)
D1=examples/27_industry_silicon_formal_benchmarks/01_opentitan_jaspergold_fpv
veloformal prove $D1/prim_assert.sv $D1/prim_secded_39_32_enc.sv $D1/prim_secded_39_32_dec.sv \
    $D1/prim_secded_39_32_tb.sv $D1/prim_secded_39_32_assert_fpv.sv $D1/prim_secded_39_32_bind_fpv.sv \
    -I $D1 -D FPV_ON --top prim_secded_39_32_tb --solver bitwuzla --depth 2
veloformal contract $D1/prim_util_pkg.sv $D1/prim_leading_one_ppc.sv $D1/prim_arbiter_ppc.sv \
    -I $D1 -G N=4 --top prim_arbiter_ppc --spec $D1/prim_arbiter_ppc.vfc --solver bitwuzla --vacuity

# 02: YosysHQ/picorv32 multi-cycle RV32I CPU
D2=examples/27_industry_silicon_formal_benchmarks/02_picorv32_riscv_formal
veloformal contract $D2/picorv32.v -D RISCV_FORMAL --no-formal --top picorv32 \
    --spec $D2/picorv32_rvfi.vfc --solver bitwuzla --engine kind --depth 10 --vacuity

# 03: olofk/serv bit-serial RISC-V CPU (ALU + full 11-file core)
D3=examples/27_industry_silicon_formal_benchmarks/03_serv_bitserial_riscv
veloformal contract $D3/serv_alu.v --top serv_alu --spec $D3/serv_alu.vfc --solver bitwuzla --vacuity
veloformal contract $D3/serv_*.v --top serv_top --spec $D3/serv_top.vfc --solver bitwuzla --engine pdr --vacuity

# 04: ETH Zurich / OpenHW PULP common_cells (cc_lzc, gray codec, cc_fifo)
D4=examples/27_industry_silicon_formal_benchmarks/04_pulp_common_cells
veloformal audit $D4/cc_pkg.sv $D4/cc_lzc.sv -I $D4/include -G Width=8 --top cc_lzc --spec $D4/cc_lzc.vfc
veloformal contract $D4/cc_binary_to_gray.sv $D4/cc_gray_to_binary.sv $D4/gray_roundtrip.sv \
    --top gray_roundtrip --spec $D4/gray_codec.vfc --solver bitwuzla --vacuity
veloformal contract $D4/cc_pkg.sv $D4/cc_fifo.sv -I $D4/include -G Depth=4 -G DataWidth=8 \
    --top cc_fifo --spec $D4/cc_fifo.vfc --solver bitwuzla --engine auto --depth 12 --vacuity

# 05: ZipCPU/wb2axip AXI4-Lite->APB bridge + Xilinx Vivado real silicon bug hunt
D5=examples/27_industry_silicon_formal_benchmarks/05_wb2axip_bridges_and_bughunt
veloformal sby $D5/axil2apb.sby
veloformal contract $D5/axil2apb.v $D5/skidbuffer.v --top axil2apb --no-formal \
    --spec $D5/axil2apb.vfc --solver bitwuzla --vacuity
veloformal prove $D5/xlnxdemo.v $D5/faxil_slave.v --top xlnxdemo --solver bitwuzla --depth 15
```
