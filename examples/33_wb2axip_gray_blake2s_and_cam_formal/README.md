# Example 33 — ZipCPU WB2AXIP, PULP Gray-Code CDC Safety, BLAKE2s Crypto, OpenTitan PPC Arbiter & Forencich CAM

All upstream RTL files in this directory are **verbatim, unmodified** open-source silicon modules verified non-invasively with VeloFormal `.vfc` v1.1 contracts:

| # | Upstream Repo | Module(s) | Formal Verification Scope |
|---|---|---|---|
| **01a** | `ZipCPU/wb2axip` | `sfifo.v` (`--no-formal`) | Synchronous 16-entry FIFO: reset safety, `o_empty`/`o_full` exact fill bounds (`0..16`), exact 1-cycle push/pop/hold fill accounting, and full-FIFO reachability witness at cycle 17 |
| **01b** | `ZipCPU/wb2axip` | `wbarbiter.v` (`--no-formal`) | Wishbone B4 2-master arbiter: mutual exclusion of `o_a_ack`/`o_b_ack` and `o_a_err`/`o_b_err`, stall propagation, no spurious `o_cyc`, `o_stb => o_cyc`, and ack-requires-cyc |
| **02** | `pulp-platform/common_cells` | `cc_binary_to_gray.sv` + `cc_gray_to_binary.sv` (`Width=16`) | Exhaustive 16-bit Gray-code bijection (`gray2bin(bin2gray(x)) == x`, `bin2gray(gray2bin(g)) == g`) + **unit-distance CDC safety** (`bin2gray(x) ^ bin2gray(x+1)` strictly one-hot including `0xFFFF -> 0x0000`) |
| **03** | `secworks/blake2s` | `blake2s_G.v` | Exhaustive **RFC 7693 §3.1 BLAKE2s `G` cryptographic ARX mixing function** equivalence across all $2^{192}$ combinations of 32-bit `(a, b, c, d, m0, m1)` |
| **04** | `lowRISC/opentitan` | `prim_arbiter_ppc.sv` + `prim_arbiter_fixed.sv` (`N=8`) | Both parallel-prefix and binary-tree fixed-priority 8-port arbiters: at-most-one-hot `gnt_o`, grant-subset-of-req, `valid_o == |req_i`, work-conserving, exact `idx_o` encoding, and strict fixed-priority ordering |
| **05** | `alexforencich/verilog-cam` | `cam.v` + `cam_bram.v` + `cam_srl.v` + `priority_encoder.v` + `ram_dp.v` (`DATA_WIDTH=8`, `ADDR_WIDTH=3`) | Content Addressable Memory match-encoding invariants: `match == |match_many`, at-most-one-hot `match_single`, `match => (match_single subset match_many)`, and `match => (match_single == (1 << match_addr))` |
