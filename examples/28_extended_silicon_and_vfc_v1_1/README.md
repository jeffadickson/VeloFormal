# Example 28 — Extended Open-Source Silicon Benchmarks & `.vfc` v1.1 Showcase

This benchmark suite validates VeloFormal's **`.vfc` v1.1 Contract DSL** enhancements (`initstate`, `let` aliases, `lemma` inductive helpers, `forall i in lo..hi { ... }` unrolling, `{N{expr}}` replication, `>>>` arithmetic right shift, `sext`/`zext`, and variable-latency `ensure <label> on <done>: <resp>;`) alongside native upstream formal suites across **four real-world open-source silicon projects** — with **zero edits to any upstream RTL file**.

## Benchmark Summary

| # | Upstream Project | License | RTL Files (Verbatim) | Native Formal / SBY | `.vfc` v1.1 Contract | Key `.vfc` v1.1 Features | Result |
|---|---|---|---|---|---|---|---|
| **01** | **Google / XLSynth `bedrock-rtl`** | Apache 2.0 | `br_counter.sv`, `br_counter_incr.sv`, `br_counter_decr.sv`, `br_flow_reg_fwd.sv` | `-D BR_ASSERT_ON` (`PROVED` x4) | `br_counter.vfc`, `br_flow_reg_fwd.vfc` | `initstate`, `let`, `zext`, **`ensure ... on pop_fire:`** | **PROVED** (k=1 / PDR) + **Trust Audit PASS** |
| **02** | **ZipCPU `wbuart32`** | GPL v3 | `rtl/ufifo.v`, `rtl/txuartlite.v` | `ufifo.sby` (`prf` k=1 + `cvr` 3/3), `txuartlite.sby` (`prf` k=80 + `cvr`) | `ufifo.vfc` (`--no-formal`) | `initstate`, `let`, `zext`, `lemma` | **PROVED** (k=1 / k=80) + **SBY PASS** |
| **03** | **OpenHW Group `cv32e40p`** | SHL 0.51 | `cv32e40p_pkg.sv`, `popcnt.sv`, `ff_one.sv`, `alu_div.sv`, `alu.sv` | — | `cv32e40p_popcnt.vfc`, `cv32e40p_ff_one.vfc`, `cv32e40p_alu.vfc` | **`forall i in 0..32`**, **`>>>`**, `zext`, **`{4{1'b1}}`**, `let` | **PROVED** (PDR, 100% mutation on `popcnt`) |
| **04** | **ZipCPU `div.v` (v1.1 Showcase)** | GPL v3 | `div.v` (`-G BW=8 -G LGBW=3`) | — | `div_v1_1.vfc` (`--no-formal`) | `initstate`, `let`, `zext`, `lemma` | **PROVED** (unbounded, k=3, exact Euclidean `q = n/d`) |

## Quick Commands

```bash
# 01: Google/XLSynth Bedrock-RTL (native -D BR_ASSERT_ON + .vfc v1.1 + Trust Audit)
veloformal prove examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/br_math_pkg.sv \
  examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/br_misc_unused.sv \
  examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/br_counter.sv \
  -I examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/macros \
  -D BR_ASSERT_ON -G MaxValue=7 --top br_counter --solver bitwuzla

veloformal contract examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/br_math_pkg.sv \
  examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/br_misc_unused.sv \
  examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/br_flow_checks_valid_data_intg.sv \
  examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/br_flow_checks_valid_data_impl.sv \
  examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/br_flow_reg_fwd.sv \
  -I examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/macros -G Width=8 \
  --top br_flow_reg_fwd --spec examples/28_extended_silicon_and_vfc_v1_1/01_bedrock_rtl/br_flow_reg_fwd.vfc \
  --solver bitwuzla --vacuity

# 02: ZipCPU/wbuart32 (native .sby + .vfc v1.1)
veloformal sby examples/28_extended_silicon_and_vfc_v1_1/02_wbuart32_uart/bench/formal/ufifo.sby prf cvr
veloformal sby examples/28_extended_silicon_and_vfc_v1_1/02_wbuart32_uart/bench/formal/txuartlite.sby prf cvr
veloformal contract examples/28_extended_silicon_and_vfc_v1_1/02_wbuart32_uart/rtl/ufifo.v \
  --top ufifo --no-formal --spec examples/28_extended_silicon_and_vfc_v1_1/02_wbuart32_uart/ufifo.vfc \
  --solver bitwuzla --vacuity

# 03: OpenHW Group CV32E40P RISC-V (popcnt, ff_one, full 5-file ALU)
veloformal contract examples/28_extended_silicon_and_vfc_v1_1/03_cv32e40p_riscv/cv32e40p_ff_one.sv \
  --top cv32e40p_ff_one --spec examples/28_extended_silicon_and_vfc_v1_1/03_cv32e40p_riscv/cv32e40p_ff_one.vfc \
  --solver bitwuzla --vacuity

veloformal contract examples/28_extended_silicon_and_vfc_v1_1/03_cv32e40p_riscv/cv32e40p_pkg.sv \
  examples/28_extended_silicon_and_vfc_v1_1/03_cv32e40p_riscv/cv32e40p_ff_one.sv \
  examples/28_extended_silicon_and_vfc_v1_1/03_cv32e40p_riscv/cv32e40p_popcnt.sv \
  examples/28_extended_silicon_and_vfc_v1_1/03_cv32e40p_riscv/cv32e40p_alu_div.sv \
  examples/28_extended_silicon_and_vfc_v1_1/03_cv32e40p_riscv/cv32e40p_alu.sv \
  --top cv32e40p_alu --no-formal --spec examples/28_extended_silicon_and_vfc_v1_1/03_cv32e40p_riscv/cv32e40p_alu.vfc \
  --solver bitwuzla --vacuity

# 04: ZipCPU Hardware Divider .vfc v1.1 Exact Euclidean Arithmetic Proof
veloformal contract examples/28_extended_silicon_and_vfc_v1_1/04_vfc_v1_1_variable_latency_div/div.v \
  -G BW=8 -G LGBW=3 --top div --no-formal \
  --spec examples/28_extended_silicon_and_vfc_v1_1/04_vfc_v1_1_variable_latency_div/div_v1_1.vfc \
  --solver bitwuzla --vacuity
```
