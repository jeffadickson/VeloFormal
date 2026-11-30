# Example 39 — Pure-Rust Frontend (`slang-rs`) Interconnect & AXI-Stream Gauntlet (10 Targets: Native + `.vfc` + Cameo.Formal)

All 10 real-world interconnect & AXI-Stream blocks from `ZipCPU/wb2axip` and `alexforencich/verilog-axis` verified end-to-end through the **zero-JSON, pure-Rust `velosim-frontend/rust` (`slang-rs`)** frontend (`--frontend rust`) in **Native Upstream Formal + `.vfc` v1.1 + Cameo.Formal (`.cameo`)**:

| # | Upstream Repo | Module | Native Upstream Formal | `.vfc` v1.1 | Cameo.Formal (`.cameo`) |
|---|---|---|---|---|---|
| **01** | `ZipCPU/wb2axip` | `axilsingle.v` + `skidbuffer` + `faxil_slave` | `PROVED` (Rust frontend) | `PROVED` + covers + `NON-VACUOUS` | `PROVED` + covers + `NON-VACUOUS` |
| **02** | `ZipCPU/wb2axip` | `axildouble.v` + `skidbuffer` + `faxil_slave` | `PROVED` (Rust frontend) | `PROVED` + covers + `NON-VACUOUS` | `PROVED` + covers + `NON-VACUOUS` |
| **03** | `ZipCPU/wb2axip` | `axil2axis.v` + `skidbuffer` + `sfifo` + `faxil_slave` | `PROVED` (Rust frontend) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **04** | `ZipCPU/wb2axip` | `axisrandom.v` (AXI-Stream LFSR PRNG) | `PROVED` (Rust frontend) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **05** | `ZipCPU/wb2axip` | `axisgfsm.v` (AXI-Stream gated FSM) | Pure RTL | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **06** | `ZipCPU/wb2axip` | `axissafety.v` (AXI-Stream bus firewall) | `PROVED` (Rust frontend) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **07** | `alexforencich/verilog-axis` | `axis_register.v` (skid register) | Pure RTL | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **08** | `alexforencich/verilog-axis` | `axis_mux.v` (N:1 multiplexer) | Pure RTL | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **09** | `alexforencich/verilog-axis` | `axis_broadcast.v` (1:N broadcast) | Pure RTL | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **10** | `alexforencich/verilog-axis` | `axis_cobs_encode.v` + `axis_fifo.v` (COBS framer) | Pure RTL | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
