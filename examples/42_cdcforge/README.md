# CDCForge — VeloFormal-Proved Clock Domain Crossing (CDC) Library

**CDCForge** is a flagship, formally verified SystemVerilog CDC IP library proved end-to-end with **VeloFormal** (pure-Rust `slang-rs` frontend, non-invasive `.vfc` contracts, Cameo.Formal round-trip verification, Questa-class structural CDC/RDC analysis, 4-gate Anti-Cheating Trust Audit, and SLEC vendor equivalence).

## Theoretical & Engineering Foundations

Every CDCForge primitive directly implements the rules from:
- **Clifford E. Cummings**, *"Clock Domain Crossing (CDC) Design & Verification Techniques Using SystemVerilog"* (SNUG Boston 2008)
- **Clifford E. Cummings**, *"Simulation and Synthesis Techniques for Asynchronous FIFO Design"* (SNUG San Jose 2002)
- **AMD / Xilinx**: UG901 (Synthesis), UG903 (Constraints), UG912 (`ASYNC_REG`), UG949 (UltraFast Methodology)
- **Microchip / Actel / Microsemi**: Libero SoC / Synplify Pro / SmartTime (PolarFire, SmartFusion2, IGLOO2, RTG4)
- **Lattice Semiconductor**: Radiant / Diamond LSE & Synplify Pro (CrossLink-NX, ECP5, MachXO3, iCE40)
- **Gowin Semiconductor**: GowinSynthesis SUG100 / UG286 (GW1N, GW2A, GW5A)

## Library Modules (`rtl/`)

| Module | Function | Cummings Reference | Formal Proof Coverage |
| :--- | :--- | :--- | :--- |
| `cdcforge_sync_ff.sv` | N-stage (`STAGES >= 2`) bit/vector synchronizer with FPGA vendor attributes | SNUG 2008 §4.1 | 2-stage pipeline proof, non-vacuity, 4-way vendor SLEC, 4-gate Trust Audit |
| `cdcforge_reset_sync.sv` | Async-assert, sync-deassert reset bridge | SNUG 2003 / 2008 | Clean deassertion latency, RDC-safe release, non-vacuity |
| `cdcforge_pulse_sync.sv` | Closed-loop toggle pulse synchronizer (fast↔slow safe) | SNUG 2008 §5.2 | Busy XOR invariant, no spurious toggle, zero drop, structural CDC clean |
| `cdcforge_gray_sync.sv` | Registered Gray-code counter synchronizer | SNUG 2002 / 2008 §5.5 | Registered Gray encoding, Hamming distance ≤ 1, bijective decode, structural CDC clean |
| `cdcforge_mcp_reg.sv` | Closed-loop Multi-Cycle Path (MCP) register synchronizer | SNUG 2008 §5.6 | Payload stability while in-flight, capture data integrity, handshake safety |
| `cdcforge_async_fifo.sv` | Dual-clock asynchronous FIFO (Gray pointers + dual-port RAM) | SNUG 2002 Style #1 | Gray pointer encoding & adjacency, no overflow/underflow, monotonic pointers, structural CDC clean |
| `cdcforge_bus_mailbox.sv` | Backpressured ready/valid CDC bus mailbox | SNUG 2008 §5.6 + AXI-Stream | Valid/ready stability under backpressure, held payload stability, handshake safety |
| `cdcforge_skid_buffer.sv` | 2-entry registered ping-pong Gray CDC skid buffer (zero BRAM) | SNUG 2002 (AW=1) + Skid | 2-bit Gray adjacency, zero-BRAM registered outputs, valid/ready stability, structural CDC clean |
| `cdcforge_vendor_wrappers.sv` | Drop-in `XILINX` / `ACTEL` / `LATTICE` / `GOWIN` wrappers | Vendor App Notes | SLEC bit-exact equivalence (`GENERIC == XILINX == ACTEL == LATTICE == GOWIN`) |
| `cdcforge_buggy_cdc.sv` | Deliberately buggy CDC reference (negative test) | Anti-patterns | Caught by `veloformal cdc` (`multi_bit_cdc` + `GRAY FAIL`) |

## FPGA Family Support Matrix (`VENDOR` parameter & `constraints/`)

| `VENDOR` | Target FPGA Families | Embedded RTL Synthesis Attributes | Constraint Template |
| :--- | :--- | :--- | :--- |
| `"XILINX"` | AMD/Xilinx 7-Series, UltraScale(+), Versal | `ASYNC_REG="TRUE"`, `SHREG_EXTRACT="NO"`, `DONT_TOUCH="TRUE"` | `constraints/xilinx_vivado.xdc` |
| `"ACTEL"` | Microchip/Actel PolarFire, SmartFusion2, IGLOO2, RTG4 | `syn_preserve=1`, `syn_keep=1`, `syn_srlstyle="registers"` | `constraints/actel_microchip_libero.sdc` |
| `"LATTICE"` | Lattice CrossLink-NX, Certus-NX, ECP5, MachXO3, iCE40 | `syn_preserve=1`, `syn_keep=1`, `NOMERGE="TRUE"` | `constraints/lattice_radiant.ldc` |
| `"GOWIN"` | Gowin GW1N, GW2A, GW5A | `syn_preserve=1`, `syn_keep=1`, `syn_ramstyle="distributed_ram"` | `constraints/gowin_eda.sdc` |
| `"GENERIC"` | ASIC / Portable RTL | Clean behavioral SystemVerilog | — |

> **Tip for Rad-Tolerant / High-MTBF Designs**: On Microchip/Actel RTG4 or high-frequency UltraScale+ crossings, set `.STAGES(3)` on any CDCForge module for a 3-FF synchronizer chain.

## Quick Verification Commands

```bash
# 1. Prove any CDCForge contract with vacuity checking (default pure-Rust frontend)
veloformal contract examples/42_cdcforge/rtl/cdcforge_sync_ff.sv \
    examples/42_cdcforge/rtl/cdcforge_async_fifo.sv \
    --spec examples/42_cdcforge/contracts/cdcforge_async_fifo.vfc \
    --top cdcforge_async_fifo --vacuity

# 2. Structural CDC analysis (clean on CDCForge, catches bugs on cdcforge_buggy_cdc.sv)
veloformal cdc examples/42_cdcforge/rtl/cdcforge_sync_ff.sv \
    examples/42_cdcforge/rtl/cdcforge_skid_buffer.sv --top cdcforge_skid_buffer

# 3. 4-Gate Anti-Cheating Trust Audit
veloformal audit examples/42_cdcforge/rtl/cdcforge_sync_ff.sv \
    examples/42_cdcforge/rtl/cdcforge_gray_sync.sv \
    --spec examples/42_cdcforge/contracts/cdcforge_gray_sync.vfc \
    --top cdcforge_gray_sync --format json

# 4. Vendor SLEC Equivalence (prove XILINX / ACTEL / LATTICE / GOWIN == GENERIC)
veloformal equiv \
    --gold examples/42_cdcforge/rtl/cdcforge_sync_ff.sv \
    --gold examples/42_cdcforge/rtl/cdcforge_vendor_wrappers.sv --gold-top cdcforge_sync_generic \
    --gate examples/42_cdcforge/rtl/cdcforge_sync_ff.sv \
    --gate examples/42_cdcforge/rtl/cdcforge_vendor_wrappers.sv --gate-top cdcforge_sync_xilinx \
    --reset dst_rst_n=0

# 5. Run the full CDCForge test suite
cargo test --release -p vf-cli --test cdcforge_suite
```
