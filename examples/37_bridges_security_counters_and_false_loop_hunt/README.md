# Example 37 — AXI4-Lite↔Wishbone Bridges, Hardened Security Counters, IEEE 802.3 CRC32 & AXI-Stream Broadcast (Native vs `.vfc`)

Head-to-head **Native Upstream Formal (`ifdef FORMAL` / OpenTitan concurrent SVA) vs Paired `.vfc` v1.1** proofs on 5 production silicon blocks, plus **3 real-world engine/frontend gaps uncovered and fixed**:

### Gaps Uncovered & Fixed
1. **False combinational loop through dead parameterized branches (`crates/vf-ir/src/lib.rs`)**:
   `ZipCPU/wb2axip/rtl/axisbroadcast.v` + `sfifo.v` previously failed with `combinational loop detected involving signal 'M_AXIS_TVALID'` because `sfifo.v`'s dead parameterized muxes `(OPT_READ_ON_EMPTY && i_wr) ? 1'b0 : r_empty` and `(i_rd && OPT_WRITE_ON_FULL) ? 1'b0 : r_full` kept syntactic dependencies on `i_wr`/`i_rd` when `OPT_* == 0`. Added algebraic & constant folding in `Module::intern` (`And`/`Or`/`Not`/`RedOr`/`RedAnd`/`Eq`/`Mux`/`Zext`/`Sext`) and `Module::resize`.
2. **Indexed part-select (`+:` / `-:`) in continuous assignment / output-port LHS (`crates/vf-slang/src/lower.rs`)**:
   `axisbroadcast.v` connects `.o_fill(ign_fifo_fill[gk*(LGFIFO+1)+:LGFIFO+1])` and `.o_data(M_AXIS_TDATA[gk*DW +: DW])`. `lower_comb_lhs` previously ignored `sel_kind` (`"indexed_up"` / `"indexed_down"`), slicing `[5:5]` instead of `[9:5]`. Fixed `lower_comb_lhs` to compute `(hi, lo)` identically to procedural LHS and RHS.
3. **Conditional assignments & `case` statements inside SystemVerilog user functions (`crates/vf-slang/src/lower.rs`)**:
   `lowRISC/opentitan` `prim_crc32.sv` implements its 256-entry IEEE 802.3 CRC32 LUT via a `unique case (b)` assigning to `crc32_byte_calc = ...` inside an automatic function. `Stmt::If` and `Stmt::Case` previously forked/merged `env` and `nba`, but not `self.local_exprs`, causing the trailing `default: crc32_byte_calc = '0;` to overwrite all 256 cases. Fixed `Stmt::If` and `Stmt::Case` to fork and mux-merge `self.local_exprs` via `merge_local_maps`.

### Verification Matrix

| # | Upstream Repo | Module(s) | Native Upstream Formal | Paired `.vfc` v1.1 Contract |
|---|---|---|---|---|
| **01** | `ZipCPU/wb2axip` | `axilrd2wbsp.v` + `skidbuffer.v` + `faxil_slave.v` + `fwb_master.v` | `veloformal prove` — **PROVED** unbounded (k-induction k=1) | **PROVED** unbounded + 3/3 covers `REACHED` + 4/4 `NON-VACUOUS` |
| **02** | `ZipCPU/wb2axip` | `axilwr2wbsp.v` + `skidbuffer.v` + `faxil_slave.v` + `fwb_master.v` | `veloformal prove` — **PROVED** unbounded (k-induction k=3) | **PROVED** unbounded + 3/3 covers `REACHED` + 3/3 `NON-VACUOUS` |
| **03** | `lowRISC/opentitan` | `prim_count.sv` + `prim_count_pkg.sv` + `prim_flop.sv` (`Saturate=1` & `Saturate=0`) | `veloformal prove --reset rst_ni=0` — **PROVED** unbounded (k-induction k=1) across 14+ concurrent SVA properties including `min`/`max` function calls inside SVA | **PROVED** unbounded (redundancy `err_o == 0`, clear/set/incr/decr/saturation) + cover `REACHED` + 9/9 `NON-VACUOUS` |
| **04** | `lowRISC/opentitan` | `prim_crc32.sv` (256-entry LUT `unique case` function) | Pure RTL (no embedded SVA) | **PROVED** unbounded (reset, `set_crc_i` priority, idle hold, exact IEEE 802.3 vector `CRC32("1234") == 0x9BE3E0A3`) + cover `REACHED` + 4/4 `NON-VACUOUS` |
| **05** | `ZipCPU/wb2axip` | `axisbroadcast.v` + `sfifo.v` + `skidbuffer.v` | `veloformal prove` — **PROVED** unbounded (k-induction k=1) | **PROVED** unbounded (reset + channel 0/1 backpressure stability) + cover `REACHED` + 3/3 `NON-VACUOUS` |
