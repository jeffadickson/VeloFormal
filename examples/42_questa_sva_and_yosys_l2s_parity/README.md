# Example 42 — Questa IEEE 1800 SVA, Unbounded Yosys `mode live` (`l2s`), X-Check & Questa Tcl Parity

Demonstrates the full set of newly verified Questa Formal and Yosys/SymbiYosys parity capabilities across all 3 `velosim-frontend` implementations (`--frontend rust`, `--frontend cpp`, `--frontend csharp`):

1. **`tx_burst_sva.sv` & `tx_burst_sva_buggy.sv`** — IEEE 1800 SVA sequence/property operators (`throughout`, `accept_on`, `reject_on`, `sync_accept_on`, `sync_reject_on`, `first_match`, `intersect`, `within`, `#=#` `followed_by`, multi-step consequents `req |-> ##1 mid ##1 ack`) and reversed async-reset sensitivity `@(negedge rst_n or posedge clk)`.
2. **`fair_arbiter_l2s.sv` & `fair_arbiter_l2s.sby`** — Multi-task SymbiYosys (`prove`, `live`, `cover`) where `mode live` proves **unbounded liveness** via COI-pruned Biere Liveness-to-Safety (`l2s`), pruning out an unrelated 16-bit datapath counter before building shadow latches.
3. **`xcheck_alu_shift.sv`** — Bit-accurate X-Check shift propagation (`(uninit_reg << 2)[0]` proved `X-FREE`) paired with IEEE 1800 division-by-zero X generation (`data_in / divisor` caught as `X-LEAK`).
4. **`questa_tcl_parity.do`** — Questa `.do` Tcl runner with `set`/`$var` expansion, `\` line continuations, and `vlog -work work` flag handling.

## Commands

```bash
# 1. Prove clean IEEE 1800 SVA burst controller (try --frontend rust, cpp, or csharp!)
veloformal prove examples/42_questa_sva_and_yosys_l2s_parity/tx_burst_sva.sv --engine auto
veloformal cover examples/42_questa_sva_and_yosys_l2s_parity/tx_burst_sva.sv --depth 10

# 2. Catch mid-burst `busy` drop via `busy throughout (##2 ack)`
veloformal bmc examples/42_questa_sva_and_yosys_l2s_parity/tx_burst_sva_buggy.sv --depth 6

# 3. Run multi-task `.sby` with unbounded `mode live` (`l2s`)
veloformal sby examples/42_questa_sva_and_yosys_l2s_parity/fair_arbiter_l2s.sby

# 4. Bit-accurate X-Check shift (`X-FREE`) vs div-by-zero (`X-LEAK`)
veloformal xcheck examples/42_questa_sva_and_yosys_l2s_parity/xcheck_alu_shift.sv --target aligned_lsb
veloformal xcheck examples/42_questa_sva_and_yosys_l2s_parity/xcheck_alu_shift.sv --target quot_out

# 5. Run Questa `.do` Tcl script with `$var` expansion & `\` continuations
veloformal tcl examples/42_questa_sva_and_yosys_l2s_parity/questa_tcl_parity.do
```
