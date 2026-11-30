# Example 36 — `veloformal prove --reset` + OpenTitan Native SVA & ZipCPU AXI4-Lite/APB Bridges (Native vs `.vfc`)

Demonstrates our new `veloformal prove --reset <sig>=<0|1>` CLI option unlocking uninitialized-register OpenTitan modules with native concurrent SVA, alongside full head-to-head **Native Upstream Formal vs `.vfc` v1.1** proofs on 4 production silicon blocks:

| # | Upstream Repo | Module(s) | Native Upstream Formal | Paired `.vfc` v1.1 Contract |
|---|---|---|---|---|
| **01** | `lowRISC/opentitan` | `prim_fifo_sync.sv` + `prim_fifo_sync_cnt.sv` + `prim_fifo_assert.svh` | `veloformal prove --reset rst_ni=0` — **PROVED** unbounded (k-induction k=1) across all native OpenTitan concurrent SVA properties | **PROVED** unbounded + 2/2 covers `REACHED` + 4/4 `NON-VACUOUS` |
| **02** | `ZipCPU/wb2axip` | `axilempty.v` + `faxil_slave.v` | `veloformal prove` — **PROVED** unbounded (k-induction k=2) | **PROVED** unbounded + 2/2 covers `REACHED` + 6/6 `NON-VACUOUS` |
| **03** | `ZipCPU/wb2axip` | `axil2apb.v` + `faxil_slave.v` + `fapb_master.v` + `skidbuffer.v` | `veloformal prove` — **PROVED** unbounded (k-induction k=17) across full AXI4-Lite ↔ AMBA APB bridge | **PROVED** unbounded (AXI4-Lite + AMBA APB invariants) + 2/2 covers `REACHED` + 5/5 `NON-VACUOUS` |
| **04** | `lowRISC/opentitan` | `prim_onehot_check.sv` (`EnableAlertTriggerSVA=0`) | `veloformal prove --reset rst_ni=0` — **PROVED** unbounded across all native concurrent SVA properties | **PROVED** unbounded + 2/2 covers `REACHED` + 4/4 `NON-VACUOUS` |
