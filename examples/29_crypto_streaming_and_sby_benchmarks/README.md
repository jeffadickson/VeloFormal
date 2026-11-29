# Example 29 — Crypto, AXI-Stream, OpenTitan Security Primitives & YosysHQ SBY Official Benchmarks

This benchmark suite expands VeloFormal's real-world open-source formal verification corpus across **four more production silicon & formal repositories** — with **zero edits to any upstream RTL or `.sby` file**.

## Benchmark Summary

| # | Upstream Project | License | RTL / SBY Files (Verbatim) | Verification Mode | Result |
|---|---|---|---|---|---|
| **01** | **Alex Forencich `verilog-axis`** | MIT | `axis_register.v`, `axis_broadcast.v` | `.vfc` v1.1 (`initstate`, `let`, `forall i in 0..4`) | **PROVED** (unbounded, k=1), all covers & non-vacuous |
| **02** | **Joachim Strömbergson `secworks/aes`** | BSD-2-Clause | `aes_sbox.v`, `aes_inv_sbox.v` | `.vfc` v1.1 (no fixed points, no opposite fixed points, FIPS-197 KATs, GF($2^8$) injectivity/bijectivity across all $2^{32}$ inputs) | **PROVED** (unbounded, PDR), 15/15 non-vacuous each |
| **03** | **lowRISC `opentitan`** | Apache 2.0 | `prim_fifo_sync.sv` (+ `prim_fifo_sync_cnt.sv`), `prim_onehot_enc.sv`, `prim_onehot_check.sv` | `.vfc` v1.1 (`initstate`, `let`, `lemma`, `zext`, `forall i in 0..32`) | **PROVED** (k=1 / PDR across all $2^{38}$ `(oh_i, addr_i, en_i)` states) |
| **04** | **YosysHQ `sby` Official Examples** | ISC | `puzzles/wolf_goat_cabbage.sby`, `puzzles/pour_853_to_4.sby`, `fifo/golden/fifo.sby` | Native `veloformal sby` | **PASS** (puzzles @ cycle 7; FIFO `basic`, `cover` 8/8, `bigtest` 101-cycle deep cover) |

## Quick Commands

```bash
# 01: Alex Forencich verilog-axis (AXI-Stream register & 1-to-4 broadcaster)
veloformal contract examples/29_crypto_streaming_and_sby_benchmarks/01_verilog_axis/axis_register.v \
  --top axis_register --spec examples/29_crypto_streaming_and_sby_benchmarks/01_verilog_axis/axis_register.vfc --solver bitwuzla --vacuity

veloformal contract examples/29_crypto_streaming_and_sby_benchmarks/01_verilog_axis/axis_broadcast.v \
  --top axis_broadcast --spec examples/29_crypto_streaming_and_sby_benchmarks/01_verilog_axis/axis_broadcast.vfc --solver bitwuzla --vacuity

# 02: secworks/aes FIPS-197 S-Box & Inverse S-Box cryptographic proofs
veloformal contract examples/29_crypto_streaming_and_sby_benchmarks/02_secworks_aes/aes_sbox.v \
  --top aes_sbox --spec examples/29_crypto_streaming_and_sby_benchmarks/02_secworks_aes/aes_sbox.vfc --solver bitwuzla --vacuity

veloformal contract examples/29_crypto_streaming_and_sby_benchmarks/02_secworks_aes/aes_inv_sbox.v \
  --top aes_inv_sbox --spec examples/29_crypto_streaming_and_sby_benchmarks/02_secworks_aes/aes_inv_sbox.vfc --solver bitwuzla --vacuity

# 03: OpenTitan prim_fifo_sync, prim_onehot_enc, & prim_onehot_check
OT=examples/29_crypto_streaming_and_sby_benchmarks/03_opentitan_fifo_and_onehot
veloformal contract $OT/prim_assert.sv $OT/prim_util_pkg.sv $OT/prim_fifo_sync_cnt.sv $OT/prim_fifo_sync.sv \
  -I $OT -D SYNTHESIS --top prim_fifo_sync --no-formal --spec $OT/prim_fifo_sync.vfc --solver bitwuzla --vacuity

veloformal contract $OT/prim_assert.sv $OT/prim_util_pkg.sv $OT/prim_mubi_pkg.sv $OT/prim_onehot_check.sv \
  -I $OT -D SYNTHESIS --top prim_onehot_check --no-formal --spec $OT/prim_onehot_check.vfc --solver bitwuzla --vacuity

# 04: YosysHQ/sby Official Examples
veloformal sby examples/29_crypto_streaming_and_sby_benchmarks/04_yosyshq_sby_official/puzzles/wolf_goat_cabbage.sby
veloformal sby examples/29_crypto_streaming_and_sby_benchmarks/04_yosyshq_sby_official/puzzles/pour_853_to_4.sby
veloformal sby examples/29_crypto_streaming_and_sby_benchmarks/04_yosyshq_sby_official/fifo/fifo.sby basic cover bigtest
```
