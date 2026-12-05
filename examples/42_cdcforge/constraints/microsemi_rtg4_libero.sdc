# =============================================================================
# CDCForge — Microsemi / Microchip RTG4 Space-Flight SDC Constraints (Libero SoC)
# =============================================================================
# RTG4 Architecture Notes:
#   - 65nm rad-tolerant Flash FPGA with built-in silicon TMR SLE flip-flops.
#   - No native ASYNC_REG placement directive: tight inter-stage `set_max_delay`
#     forces Libero P&R to place sync_s0, sync_s1, and sync_s2 in adjacent SLEs.
#   - Use STAGES = 3 for destination clocks > 125 MHz (default in
#     `cdcforge_sync_rtg4`); STAGES = 2 is sufficient for <= 125 MHz with
#     tight inter-stage routing.
#   - Inter-stage budget: `2.5 ns` accounts for RTG4 SLE t_co + t_su + internal
#     TMR voter + SET filter (~1.5-1.7 ns worst-case PVT+TID) plus ~0.8 ns local
#     adjacent routing. (Use 2.0 ns only if SET filter is explicitly bypassed.)
#   - Pair inter-clock `set_max_delay` with `set_false_path -hold` (and
#     `-ignore_clock_latency` on Libero v2024.2+). Do NOT use `set_clock_groups`.
# =============================================================================

set min_period 6.6

# 1. Inter-clock CDC entry (both directions: src_clk <-> dst_clk)
set_max_delay $min_period -from [get_clocks src_clk] -to [get_cells -hier {*sync_s0*}]
set_false_path -hold      -from [get_clocks src_clk] -to [get_cells -hier {*sync_s0*}]

set_max_delay $min_period -from [get_clocks dst_clk] -to [get_cells -hier {*u_ack_sync*sync_s0* *u_sync_r2w*sync_s0*}]
set_false_path -hold      -from [get_clocks dst_clk] -to [get_cells -hier {*u_ack_sync*sync_s0* *u_sync_r2w*sync_s0*}]

# 2. CRITICAL: Tight inter-stage constraints force adjacent RTG4 TMR SLE placement
#    across both resolution hops (s0 -> s1 and s1 -> s2) while remaining closable
#    at 125C / 1.14V / EOL-TID with SET filtering enabled.
set_max_delay 2.5 -from [get_cells -hier {*sync_s0*}] -to [get_cells -hier {*sync_s1*}]
set_max_delay 2.5 -from [get_cells -hier {*sync_s1*}] -to [get_cells -hier {*sync_s2*}]

# 3. MCP / Bus Mailbox payload path
set_max_delay $min_period -from [get_cells -hier {*hold_reg* *msg_reg*}] -to [get_cells -hier {*dst_data*}]
set_false_path -hold      -from [get_cells -hier {*hold_reg* *msg_reg*}] -to [get_cells -hier {*dst_data*}]

# 4. Async reset assertion on cdcforge_reset_sync
set_false_path -to [get_pins -hier {*u_rst_sync*/ALn}]
