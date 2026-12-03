# FPGA Dual/Triple-FF Synchronizer Placement & Timing Directives Guide

One of the most important physical details in CDC engineering is **maximizing metastability resolution time** between stage 0 (`sync_pipe[0]`) and stage 1 (`sync_pipe[1]`) of a flip-flop synchronizer. Every nanosecond wasted on long inter-stage routing directly eats into the exponential MTBF margin.

**Can you force synchronizer flip-flops next to each other in every FPGA technology?**
**No — only Xilinx/AMD has a single RTL attribute (`ASYNC_REG`) that forces same-SLICE co-location automatically.** On **Gowin**, **Lattice**, and **Microsemi/Microchip (PolarFire, SmartFusion2, IGLOO2, RTG4, RTAX)**, synthesis attributes prevent optimization/merging, and **a tight inter-stage `set_max_delay` timing constraint** (plus optional physical location/region constraints) is the portable, reliable way to force the placer to co-locate the stages!

## Complete FPGA Technology Directive Matrix

| FPGA Family | `VENDOR` | RTL Synthesis Attributes | Native Same-Slice Co-Location? | How to Force Adjacent Placement | Special Notes |
| :--- | :--- | :--- | :---: | :--- | :--- |
| **AMD / Xilinx** (7-Series, UltraScale+, Versal) | `"XILINX"` | `ASYNC_REG="TRUE"`, `SHREG_EXTRACT="NO"`, `DONT_TOUCH="TRUE"` | **YES** (automatic via `ASYNC_REG`) | `ASYNC_REG="TRUE"` packs stages into same SLICE/CLB; add `set_max_delay -datapath_only` on entry + `set_bus_skew` on Gray buses | Enables `report_synchronizer_mtbf` in Vivado (UG903/UG912) |
| **Gowin** (GW1N, GW2A, GW2AR, GW5A — Tang 20K) | `"GOWIN"` | `syn_preserve=1`, `syn_keep=1` | No RTL attr | **Tight inter-stage `set_max_delay 1.5`** in `.sdc` (`sync_pipe[0]` → `sync_pipe[1]`); optional explicit `.cst` `INS_LOC` into same CFU (`R<y>C<x>[0][A/B]`) | `syn_ramstyle="distributed_ram"` for small async FIFOs |
| **Lattice** (CrossLink-NX, Certus-NX, ECP5, MachXO3, iCE40) | `"LATTICE"` | `syn_preserve=1`, `syn_keep=1`, `NOMERGE="TRUE"` | No RTL attr | **Tight inter-stage `set_max_delay`** (`0.5 * T_dst` or `1.0–1.5 ns`) in `.ldc`/`.sdc`; optional `UGROUP` / `LOCATE` | Works in both LSE and Synplify Pro for Lattice |
| **Microchip / Actel** (PolarFire, SmartFusion2, IGLOO2) | `"ACTEL"` | `syn_preserve=1`, `syn_keep=1`, `syn_srlstyle="registers"` | No RTL attr | **Tight inter-stage `set_max_delay 1.5`** in Libero SDC; optional PDC `create_region` / `assign_region` | Libero v2024.2+ adds `set_max_delay -ignore_clock_latency` |
| **Microsemi / Microchip RTG4** (Space Rad-Tolerant) | `"RTG4"` | `syn_preserve=1`, `syn_keep=1`, `syn_srlstyle="registers"` | No RTL attr | **Tight inter-stage `set_max_delay 1.5`** on `[0]->[1]` and `[1]->[2]` in Libero SDC + optional PDC cluster | Every RTG4 `SLE` has built-in silicon TMR; use `STAGES=3` |
| **Microsemi / Actel RTAX-S/SL** (Space Antifuse Rad-Hard) | `"RTAX"` | `syn_preserve=1`, `syn_keep=1`, `syn_radhardlevel="none"` | No RTL attr | **Tight inter-stage `set_max_delay 2.0`** in Designer SDC + optional PDC `set_location` / `create_region` | RTAX R-cells have built-in hardware TMR; `syn_radhardlevel="none"` avoids soft-TMR voter split on metastable stage 0! Use `STAGES=3`. |

## Why Tight Inter-Stage `set_max_delay` Works Everywhere

When you constrain the Q→D path between `sync_pipe[0]` and `sync_pipe[1]` to **1.0–2.0 ns** (much tighter than the destination clock period):
1. Static timing analysis flags any placement where `sync_pipe[0]` and `sync_pipe[1]` are routed across multiple tiles.
2. Timing-driven Place & Route (Gowin P&R, Libero SmartTime, Lattice Radiant/Diamond, Designer for RTAX) automatically pulls `sync_pipe[0]` and `sync_pipe[1]` into the same or adjacent logic tile/slice, maximizing the remaining clock period for metastability resolution.
3. Unlike hardcoded `LOC`/`INS_LOC` coordinates, tight inter-stage `set_max_delay` is **100% portable** across device densities, floorplan changes, and multi-instance designs.
