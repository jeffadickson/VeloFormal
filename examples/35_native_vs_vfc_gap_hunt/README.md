# Example 35 — Head-to-Head Native Upstream SVA/Formal vs `.vfc` v1.1 Gap Hunt

Every target in this directory is verified **twice** on verbatim, unmodified upstream RTL:
1. **Native Upstream Format** (`veloformal prove` running the upstream project's own `` `ifdef FORMAL `` bus property modules or IEEE 1800 concurrent SVA `assert property` macros — zero `.vfc`).
2. **VeloFormal `.vfc` v1.1** (`veloformal contract --vacuity` — non-invasive external contract).

| # | Upstream Repo | Module(s) | Native Upstream Formal | Paired `.vfc` v1.1 Contract | Gap Found & Closed |
|---|---|---|---|---|---|
| **01** | `ZipCPU/wb2axip` | `wbarbiter.v` + `fwb_master.v` + `fwb_slave.v` | **PROVED** unbounded (k-induction k=1) | **PROVED** unbounded (PDR, 2/2 covers, 7/7 non-vacuous) | Clean parity |
| **02** | `ZipCPU/wb2axip` | `axilgpio.v` + `faxil_slave.v` + `faxil_register.v` + `skidbuffer.v` | **PROVED** unbounded (k-induction k=2) | **PROVED** unbounded (k-induction k=1, 2/2 covers, 5/5 non-vacuous) | Clean parity (after `lower_initial` `Stmt::If` fix) |
| **03** | `lowRISC/opentitan` | `prim_arbiter_ppc.sv` + `prim_leading_one_ppc.sv` + `prim_util_pkg.sv` | **PROVED** unbounded (k-induction k=1) across all 10 native concurrent SVA assertions including `RoundRobin_A` | **PROVED** unbounded (k-induction k=1, 2/2 covers, 6/6 non-vacuous incl. `round_robin_fairness`) | **Closed SVA gap**: `lower_assertion_bool` skipped leading `##N` on element 0 of `SeqConcat` (`##1 ... \|-> ...`) |
