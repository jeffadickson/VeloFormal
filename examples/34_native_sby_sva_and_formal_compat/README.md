# Example 34 — 100% Native Upstream `.sby` & IEEE 1800 SVA Compatibility Suite (Zero `.vfc` Required)

Demonstrates that VeloFormal runs **verbatim, unmodified upstream formal suites directly** — supporting native SymbiYosys (`.sby`), native `` `ifdef FORMAL `` SVA, and native OpenTitan concurrent `assert property` SVA macros without forcing users into `.vfc`:

| # | Upstream Repo | Native Format & Files | VeloFormal Command | Verification Result |
|---|---|---|---|---|
| **01a** | `ZipCPU/wb2axip` | Native `` `ifdef FORMAL `` (`sfifo.v`) | `veloformal prove sfifo.v --top sfifo` | **PROVED** unbounded (k-induction k=1) |
| **01b** | `ZipCPU/wb2axip` | Native `` `ifdef FORMAL `` (`skidbuffer.v`, default + `OPT_LOWPOWER=1, OPT_OUTREG=1`) | `veloformal prove -D SKIDBUFFER skidbuffer.v --top skidbuffer` | **PROVED** unbounded (both configurations) |
| **01c** | `ZipCPU/wb2axip` | Native `` `ifdef FORMAL `` (`addrdecode.v`) | `veloformal prove -D ADDRDECODE addrdecode.v --top addrdecode` | **PROVED** unbounded |
| **02a** | `YosysHQ/sby` | Native `.sby` (`docs/examples/demos/fib.sby` + `fib.sv`) | `veloformal sby fib.sby` | **PASS** across all 3 tasks: `cover` (`@8, @13, @17`), `prove` (unbounded), and `live` (fairness liveness) |
| **02b** | `YosysHQ/sby` | Native `.sby` (`docs/examples/indinv/prove_p0.sby` + `example.sv`) | `veloformal sby prove_p0.sby` | **PASS** across both tasks (`p0`, `p2` — unbounded, k=0) |
| **03a** | `lowRISC/opentitan` | Native **IEEE 1800 Concurrent SVA** (`prim_arbiter_fixed.sv` + `prim_assert_standard_macros.svh`) | `veloformal prove -I ... prim_arbiter_fixed.sv --top prim_arbiter_fixed` | **PROVED** unbounded (all 7 native OpenTitan `assert property` macros: `Priority_A`, `CheckHotOne_A`, `GntImpliesReady_A`, `ReadyAndValidImplyGrant_A`, `NoReadyValidNoGrant_A`, `IndexIsCorrect_A`, `DataFlow_A`) |
| **03b** | `lowRISC/opentitan` | Native SVA (`prim_onehot_enc.sv` + `prim_assert_yosys_macros.svh`) | `veloformal prove -I ... -D YOSYS prim_onehot_enc.sv --top prim_onehot_enc` | **PROVED** unbounded |
