# Example 31 — LiteX / SERV RISC-V, 5-Channel AXI4-Lite Register Slice & IEEE 802.3 Ethernet CRC32

All upstream RTL files in this directory are **verbatim, unmodified** open-source silicon modules verified non-invasively with VeloFormal `.vfc` v1.1 contracts:

| # | Upstream Project | Module(s) | Formal Verification Scope |
|---|---|---|---|
| **02a** | LiteX (`pythondata-cpu-serv`) / `olofk/serv` | `serv_alu.v` (`W=4` QERV nibble-serial mode) | Bit-exact boolean unit (`XOR`/`0`/`OR`/`AND`), `i_buf` passthrough, 2-cycle carry-initialized addition & two's-complement subtraction, and equality comparator |
| **02b** | LiteX (`pythondata-cpu-serv`) / `olofk/serv` | `serv_compdec.v` | 32-bit passthrough, registered `o_iscomp` handshake stability on `i_ack`, and exact RV32I expansion of `C.LW`, `C.SW`, and `C.ADDI` |
| **03** | `alexforencich/verilog-axi` | `axil_register.v` + `axil_register_wr.v` + `axil_register_rd.v` | Full **5-channel ARM AMBA AXI4-Lite** protocol compliance (`AW`, `W`, `B`, `AR`, `R`): post-reset valid clear, valid & payload stability under backpressure on every channel, and all 5 channel handshake covers |
| **04** | `alexforencich/verilog-ethernet` | `lfsr.v` (IEEE 802.3 CRC32, `LFSR_POLY=32'h04C11DB7`, `GALOIS`, `REVERSE=1`, `DATA_WIDTH=8`) | Exhaustive equivalence across all $2^{40}$ `(state_in, data_in)` inputs between parallel matrix-unrolled `lfsr.v` and textbook 8-step bit-serial IEEE 802.3 CRC32 + zero fixed point & byte-lane vacuity |
