# Example 32 — Alex Forencich Production Silicon Formal Suite

All upstream RTL files in this directory are **verbatim, unmodified** production FPGA/ASIC Verilog modules from Alex Forencich (`alexforencich/*`), verified non-invasively with VeloFormal `.vfc` v1.1 contracts:

| # | Upstream Repo | Module(s) | Formal Verification Scope |
|---|---|---|---|
| **01** | `alexforencich/verilog-axi` | `axil_ram.v` (`ADDR_WIDTH=6`) | AXI4-Lite BRAM slave protocol compliance: `bresp`/`rresp == OKAY`, synchronous reset cleanup, `bvalid` & `rvalid`/`rdata` stability under backpressure, coupled `awready == wready` |
| **02a** | `alexforencich/verilog-axis` | `axis_demux.v` (4-port) | 4-port AXI-Stream demultiplexer: synchronous reset cleanup, per-port `tvalid`/`tdata`/`tlast` stability under backpressure across all 4 output ports, and all 4 port handshake covers |
| **02b** | `alexforencich/verilog-axis` | `axis_cobs_decode.v` | Consistent Overhead Byte Stuffing (COBS) decoder: reset deassertion, `m_axis_tvalid`/`tdata`/`tlast`/`tuser` stability under backpressure, and decoded packet witnesses |
| **03a** | `alexforencich/verilog-uart` | `uart_tx.v` | UART transmitter: idle-high mark discipline (`!busy => txd`), reset safety, `s_axis_tready`/`busy` mutual exclusion, and start-bit transition on byte acceptance |
| **03b** | `alexforencich/verilog-uart` | `uart_rx.v` | UART receiver: reset clearing of `m_axis_tvalid`/`busy`/`overrun_error`/`frame_error`, stalled `tvalid` hold, and overrun-implies-unconsumed-valid invariant |
| **04** | `alexforencich/verilog-i2c` | `i2c_master.v` (30 KB) | Open-drain I2C master electrical safety (`scl_o == 0`, `sda_o == 0` always), reset bus release (`scl_t`/`sda_t == 1`), and AXI-Stream read-data channel stability under backpressure |
| **05** | `alexforencich/verilog-ethernet` | `axis_eth_fcs.v` + `lfsr.v` | Ethernet Frame Check Sequence (CRC32) accumulator: always-ready sink, reset clear, and exact 1-cycle `output_fcs_valid` pulse iff `prev(s_axis_tvalid && s_axis_tlast)` |
