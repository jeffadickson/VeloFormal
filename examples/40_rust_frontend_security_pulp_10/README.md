# Example 40 — Pure-Rust Frontend (`slang-rs`) OpenTitan Security & PULP `common_cells` Suite (10 Targets: `.vfc` + Cameo.Formal)

All 10 real-world security primitives & silicon building blocks from `lowRISC/opentitan` and `pulp-platform/common_cells` verified through the **zero-JSON, pure-Rust `velosim-frontend/rust` (`slang-rs`)** frontend (`--frontend rust`) in both **`.vfc` v1.1** and **Cameo.Formal (`.cameo`)**:

| # | Upstream Repo | Module | `.vfc` v1.1 | Cameo.Formal (`.cameo`) |
|---|---|---|---|---|
| **01** | `lowRISC/opentitan` | `prim_edge_detector.sv` + `prim_flop.sv` | `PROVED` + 2/2 covers + `NON-VACUOUS` | `PROVED` + 2/2 covers + `NON-VACUOUS` |
| **02** | `lowRISC/opentitan` | `prim_blanker.sv` + `prim_and2.sv` | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **03** | `lowRISC/opentitan` | `prim_dom_and_2share.sv` (2-share masked DOM AND) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **04** | `lowRISC/opentitan` | `prim_ascon_sbox.sv` (NIST Ascon 5-bit S-box) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **05** | `lowRISC/opentitan` | `prim_diff_decode.sv` (differential alert decoder) | `PROVED` + 2/2 covers + `NON-VACUOUS` | `PROVED` + 2/2 covers + `NON-VACUOUS` |
| **06** | `pulp-platform/common_cells` | `cc_edge_detect.sv` + `cc_sync_wedge.sv` | `PROVED` + 2/2 covers + `NON-VACUOUS` | `PROVED` + 2/2 covers + `NON-VACUOUS` |
| **07** | `pulp-platform/common_cells` | `cc_heaviside.sv` + `cc_pkg.sv` | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **08** | `pulp-platform/common_cells` | `cc_lfsr_8bit.sv` | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **09** | `pulp-platform/common_cells` | `cc_lfsr_16bit.sv` | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **10** | `pulp-platform/common_cells` | `cc_fall_through_register.sv` + `cc_fifo.sv` | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
