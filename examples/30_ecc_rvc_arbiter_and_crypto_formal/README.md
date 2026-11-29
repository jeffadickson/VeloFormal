# Example 30 — ECC (SECDED), RISC-V RVC Decoder, PULP Bit-Ops, Round-Robin Arbiter & ChaCha20 Formal Proofs

All upstream RTL files in this directory are **verbatim, unmodified** open-source silicon modules verified non-invasively with VeloFormal `.vfc` v1.1 contracts:

| # | Upstream Project | Module(s) | Formal Verification Scope |
|---|---|---|---|
| **01** | `lowRISC/opentitan` | `prim_secded_hamming_39_32_enc.sv` + `prim_secded_hamming_39_32_dec.sv` | Exhaustive Hamming(39,32) SECDED proof across all $2^{32}$ data words and all 39 codeword bit positions: zero-error round-trip, **Single-Bit Error Correction (SEC)**, and **Double-Bit Error Detection (DED)** |
| **02** | `lowRISC/ibex` | `ibex_compressed_decoder.sv` + `ibex_pkg.sv` | Production RISC-V RVC (16-bit → 32-bit) expander: `is_compressed_o`, 32-bit passthrough, `16'h0000` illegal detection, and exact RV32I expansion for `C.MV`, `C.ADD`, and `C.ADDI` |
| **03** | `pulp-platform/common_cells` | `cc_lzc.sv` (`Width=16`) & `cc_popcount.sv` (`InputWidth=16`) | Exhaustive leading-zero-count specification (`empty_o`, exact MSB position, zero upper bits) and exact 16-bit Hamming weight equivalence |
| **04** | `alexforencich/verilog-axis` | `arbiter.v` + `priority_encoder.v` (`ARB_TYPE_ROUND_ROBIN=1`) | Unbounded proof of 4-port round-robin arbiter: mutual exclusion (at-most-one-hot `grant`), `grant_valid`, `grant_encoded`, grant-only-requested, work-conserving, and idle-when-no-request |
| **05** | `secworks/chacha` | `chacha_qr.v` | Exhaustive RFC 7539 §2.1 ChaCha20 Quarter-Round ARX equivalence across all $2^{128}$ combinations of `(a, b, c, d)` + official §2.1.1 test vector witness |
