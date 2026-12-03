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
| `cdcforge_vendor_wrappers.sv` | Drop-in `XILINX` / `ACTEL` / `RTG4` / `RTAX` / `LATTICE` / `GOWIN` wrappers | Vendor App Notes | 6-way SLEC bit-exact equivalence (`GENERIC == XILINX == ACTEL == RTG4 == RTAX == LATTICE == GOWIN`) |
| `cdcforge_buggy_cdc.sv` | Deliberately buggy CDC reference (negative test) | Anti-patterns | Caught by `veloformal cdc` (`multi_bit_cdc` + `GRAY FAIL`) |

## FPGA Family Support Matrix (`VENDOR` parameter & `constraints/`)

See [`docs/FPGA_SYNCHRONIZER_DIRECTIVES.md`](docs/FPGA_SYNCHRONIZER_DIRECTIVES.md) for the complete cross-vendor research matrix on **forcing dual/triple-FF synchronizer stages adjacent** (native `ASYNC_REG` vs tight inter-stage `set_max_delay` + physical placement directives).

| `VENDOR` | Target FPGA Families | Embedded RTL Synthesis Attributes | Adjacent-FF Placement Strategy | Constraint Template |
| :--- | :--- | :--- | :--- | :--- |
| `"XILINX"` | AMD/Xilinx 7-Series, UltraScale(+), Versal | `ASYNC_REG="TRUE"`, `SHREG_EXTRACT="NO"`, `DONT_TOUCH="TRUE"` | **Native** (`ASYNC_REG` packs into same SLICE) | `constraints/xilinx_vivado.xdc` |
| `"ACTEL"` | Microchip/Actel PolarFire, SmartFusion2, IGLOO2 | `syn_preserve=1`, `syn_keep=1`, `syn_srlstyle="registers"` | **Timing-driven** (`set_max_delay 1.5 ns` on `[0]->[1]` + optional PDC region) | `constraints/actel_microchip_libero.sdc` |
| `"RTG4"` | Microchip/Microsemi **RTG4** (Rad-Tolerant, silicon TMR SLE) | `syn_preserve=1`, `syn_keep=1`, `syn_srlstyle="registers"` (`STAGES=3` recommended) | **Timing-driven** (`set_max_delay 1.5 ns` on `[0]->[1]` & `[1]->[2]` + PDC) | `constraints/microsemi_rtg4_libero.sdc` |
| `"RTAX"` | Microsemi/Actel **RTAX-S/SL** (Rad-Hard antifuse, silicon R-cell TMR) | `syn_preserve=1`, `syn_keep=1`, `syn_radhardlevel="none"` | **Timing-driven** (`set_max_delay 2.0 ns` on R-cell `[0]->[1]`; no soft-TMR voter split) | `constraints/microsemi_rtax_designer.sdc` |
| `"LATTICE"` | Lattice CrossLink-NX, Certus-NX, ECP5, MachXO3, iCE40 | `syn_preserve=1`, `syn_keep=1`, `NOMERGE="TRUE"` | **Timing-driven** (`set_max_delay 1.5 ns` + optional `UGROUP`) | `constraints/lattice_radiant.ldc` |
| `"GOWIN"` | Gowin GW1N, GW2A, GW5A | `syn_preserve=1`, `syn_keep=1`, `syn_ramstyle="distributed_ram"` | **Timing-driven** (`set_max_delay 1.5 ns` + optional `.cst` `INS_LOC`) | `constraints/gowin_eda.sdc` |
| `"GENERIC"` | ASIC / Portable RTL | Clean behavioral SystemVerilog | Tool-specific | — |

## Hardware Self-Checking Demo: Sipeed Tang 20K (`boards/sipeed_tang20k/`)

`boards/sipeed_tang20k/` exercises **all 8 CDCForge primitives** simultaneously in a closed-loop multi-clock hardware self-test targeting the **Sipeed Tang Nano 20K** (`GW2AR-LV18QN88C8/I7`) and **Tang Primer 20K** (`GW2A-LV18PG256C8/I7`):

- **3 Asynchronous/Coprime Clock Domains** generated from the 27 MHz oscillator via two Gowin `rPLL` instances:
  - `clk_a` (27.000 MHz) → `cdcforge_mcp_reg` → `clk_b` (37.125 MHz, 11:8 coprime) → `cdcforge_async_fifo` → `clk_c` (59.400 MHz, 11:5 coprime) → `cdcforge_bus_mailbox` → `clk_b` → `cdcforge_skid_buffer` → `clk_a`
  - Plus `cdcforge_reset_sync` (×3), `cdcforge_sync_ff`, `cdcforge_pulse_sync`, and `cdcforge_gray_sync` running concurrently.
- **Self-Checking & Error-Free Counter**: Deterministic 16-bit maximal-length LFSR generator & mirror checker with a **48-bit `pass_count`** error-free iteration counter, `error_sticky`, and `error_count` wired to the 6 onboard LEDs.
- **Formally Proved**: [`cdcforge_tang20k_selftest.vfc`](boards/sipeed_tang20k/cdcforge_tang20k_selftest.vfc) proved unbounded by VeloFormal PDR.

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
