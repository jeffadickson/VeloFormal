# Example 41 — Pure-Rust Frontend (`slang-rs`) RISC-V SERV, AXI4 & Telemetry Suite (10 Targets: `.vfc` + Cameo.Formal)

All 10 real-world RISC-V CPU, AXI4, AXI-Stream telemetry & PULP streaming blocks from `olofk/serv`, `alexforencich/verilog-axi`, `alexforencich/verilog-axis`, and `pulp-platform/common_cells` verified through the **zero-JSON, pure-Rust `velosim-frontend/rust` (`slang-rs`)** frontend (`--frontend rust`) in both **`.vfc` v1.1** and **Cameo.Formal (`.cameo`)**:

| # | Upstream Repo | Module | `.vfc` v1.1 | Cameo.Formal (`.cameo`) |
|---|---|---|---|---|
| **01** | `olofk/serv` | `serv_bufreg.v` (RISC-V bit-serial address/shift buffer) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **02** | `olofk/serv` | `serv_bufreg2.v` (RISC-V load/store shift buffer) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **03** | `olofk/serv` | `serv_ctrl.v` (RISC-V PC/branch/trap controller) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **04** | `olofk/serv` | `serv_immdec.v` (RISC-V immediate & register-index decoder) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **05** | `alexforencich/verilog-axi` | `axi_register_rd.v` (AXI4 read-channel register slice) | `PROVED` + 2/2 covers + `NON-VACUOUS` | `PROVED` + 2/2 covers + `NON-VACUOUS` |
| **06** | `alexforencich/verilog-axi` | `axi_register_wr.v` (AXI4 write-channel register slice) | `PROVED` + 2/2 covers + `NON-VACUOUS` | `PROVED` + 2/2 covers + `NON-VACUOUS` |
| **07** | `alexforencich/verilog-axis` | `axis_stat_counter.v` (AXI-Stream telemetry counter) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **08** | `alexforencich/verilog-axis` | `axis_rate_limit.v` (AXI-Stream token-bucket rate limiter) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **09** | `alexforencich/verilog-axis` | `axis_frame_len.v` (AXI-Stream frame-length monitor) | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
| **10** | `pulp-platform/common_cells` | `cc_lossy_valid_to_stream.sv` | `PROVED` + cover + `NON-VACUOUS` | `PROVED` + cover + `NON-VACUOUS` |
