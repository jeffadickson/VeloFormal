# =============================================================================
# CDCForge — Microchip / Actel Libero SoC SDC Constraints
#            (PolarFire, SmartFusion2, IGLOO2)
# =============================================================================
# IMPORTANT:
#   1. Do NOT use `set_clock_groups -asynchronous` across clocks carrying Gray
#      buses or MCP payloads — it overrides `set_max_delay` in SmartTime!
#   2. Pair every inter-clock `set_max_delay` with `set_false_path -hold` so
#      SmartTime does not attempt to fix meaningless inter-clock hold checks.
#   3. On Libero v2024.2+, add `-ignore_clock_latency` to inter-clock set_max_delay.
# =============================================================================

set min_period 5.0

# 1. Inter-clock CDC entry (both directions: src_clk <-> dst_clk)
set_max_delay $min_period -from [get_clocks src_clk] -to [get_cells -hier {*sync_s0*}]
set_false_path -hold      -from [get_clocks src_clk] -to [get_cells -hier {*sync_s0*}]

set_max_delay $min_period -from [get_clocks dst_clk] -to [get_cells -hier {*u_ack_sync*sync_s0* *u_sync_r2w*sync_s0*}]
set_false_path -hold      -from [get_clocks dst_clk] -to [get_cells -hier {*u_ack_sync*sync_s0* *u_sync_r2w*sync_s0*}]

# 2. CRITICAL: Tight inter-stage constraint (same clock) forces adjacent SLE placement
#    to maximize metastability resolution slack t_res and MTBF.
set_max_delay 1.5 -from [get_cells -hier {*sync_s0*}] -to [get_cells -hier {*sync_s1*}]
set_max_delay 1.5 -from [get_cells -hier {*sync_s1*}] -to [get_cells -hier {*sync_s2*}]

# 3. MCP / Bus Mailbox payload path (data must settle before req synchronizer exits)
set_max_delay $min_period -from [get_cells -hier {*hold_reg* *msg_reg*}] -to [get_cells -hier {*dst_data*}]
set_false_path -hold      -from [get_cells -hier {*hold_reg* *msg_reg*}] -to [get_cells -hier {*dst_data*}]

# 4. Async reset assertion on cdcforge_reset_sync
set_false_path -to [get_pins -hier {*u_rst_sync*/ALn}]
