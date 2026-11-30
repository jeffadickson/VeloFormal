# Example 38 — Triple-Mode Verification: Native Upstream Formal vs `.vfc` v1.1 vs Cameo.Formal (`.cameo`)

Every benchmark in this suite is verified side-by-side in **all three specification formats** without touching verbatim upstream RTL:
1. **Native Upstream Formal** (OpenTitan concurrent SVA / ZipCPU `` `ifdef FORMAL ``)
2. **VeloFormal Contract DSL (`.vfc` v1.1)** with `--vacuity`
3. **Cameo.Formal (`.cameo`)** via `vf-cameo` with `--vacuity`

### Gaps Uncovered & Fixed
1. **`.vfc` bitvector literal width cap (`crates/vf-dsl/src/lexer.rs`)**:
   Cameo.Formal cleanly parsed `320'h0` for OpenTitan's 320-bit NIST Ascon-128 permutation round (`prim_ascon_round.sv`), whereas `vf-dsl` artificially rejected bitvector literals wider than 256 bits (`out of range 1..=256`). Raised `vf-dsl`'s limit to **4096 bits** (unlocking 320-bit Ascon, 512-bit SHA-512, 1600-bit Keccak/SHA-3, and wide bus vectors).
2. **`vf-cameo` v1.1 parity (`crates/vf-cameo/src/{ast_json.rs, native_parser.rs, emit_cameo.rs}`)**:
   Upgraded `vf-cameo` to support `initstate` (`ExprKind::InitState`), true signed arithmetic right shift `>>>` (`BinOp::AShr` instead of logical `BinOp::Shr`), `ExprKind::Replicate`, `EnsureTiming::On`, `lemmas`, and `lets`.

### Triple-Mode Verification Matrix

| # | Upstream Repo | Module(s) | Native Upstream Formal | Paired `.vfc` v1.1 | Paired Cameo.Formal (`.cameo`) |
|---|---|---|---|---|---|
| **01** | `lowRISC/opentitan` | `prim_arbiter_tree.sv` (N=4 binary-tree RR arbiter) | `PROVED` unbounded (`k=1`, `--reset rst_ni=0`) | `PROVED` (PDR) + 2/2 covers + 4/4 `NON-VACUOUS` | `PROVED` (PDR) + 2/2 covers + 4/4 `NON-VACUOUS` |
| **02** | `lowRISC/opentitan` | `prim_ascon_round.sv` + `prim_ascon_sbox.sv` (320-bit NIST Ascon-128) | Pure RTL (no embedded SVA) | `PROVED` (PDR) exact 320-bit round-0 vector + cover + 5/5 `NON-VACUOUS` | `PROVED` (PDR) exact 320-bit round-0 vector + cover + 5/5 `NON-VACUOUS` |
| **03** | `ZipCPU/wb2axip` | `axilsafety.v` (1,449-line AXI4-Lite bus firewall) + `skidbuffer` + `faxil_slave` + `faxil_master` | `PROVED` unbounded (`k=10`) | `PROVED` (`k=1`) + 2/2 covers + 4/4 `NON-VACUOUS` | `PROVED` (`k=1`) + 2/2 covers + 4/4 `NON-VACUOUS` |
| **04** | `ZipCPU/wb2axip` | `axisswitch.v` (AXI-Lite controlled 4:1 AXI-Stream switch) + `skidbuffer` + `faxil_slave` | `PROVED` unbounded (`k=2`) | `PROVED` (`k=1`) + 2/2 covers + 4/4 `NON-VACUOUS` | `PROVED` (`k=1`) + 2/2 covers + 4/4 `NON-VACUOUS` |
