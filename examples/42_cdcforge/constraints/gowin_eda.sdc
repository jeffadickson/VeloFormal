# =============================================================================
# CDCForge — Gowin EDA SDC Timing Constraints (GW1N, GW2A / Tang 20K, GW5A)
# =============================================================================
# Reference: Gowin Timing Constraints User Guide (SUG940)
#
# IMPORTANT:
#   - Do NOT use `set_clock_groups -asynchronous` across Gray/MCP crossings
#     (it overrides `set_max_delay` in Gowin Timing Analyzer).
#   - Pair every inter-clock `set_max_delay` with `set_false_path -hold`.
# =============================================================================

set min_period 5.0

# 1. Inter-clock CDC entry (both directions: src_clk <-> dst_clk)
set_max_delay $min_period -from [get_clocks src_clk] -to [get_cells -hier {*sync_s0*}]
set_false_path -hold      -from [get_clocks src_clk] -to [get_cells -hier {*sync_s0*}]

set_max_delay $min_period -from [get_clocks dst_clk] -to [get_cells -hier {*u_ack_sync*sync_s0* *u_sync_r2w*sync_s0*}]
set_false_path -hold      -from [get_clocks dst_clk] -to [get_cells -hier {*u_ack_sync*sync_s0* *u_sync_r2w*sync_s0*}]

# 2. CRITICAL: Tight inter-stage constraint forces adjacent CFU placement on Gowin
set_max_delay 1.5 -from [get_cells -hier {*sync_s0*}] -to [get_cells -hier {*sync_s1*}]
set_max_delay 1.5 -from [get_cells -hier {*sync_s1*}] -to [get_cells -hier {*sync_s2*}]

# 3. MCP / Bus Mailbox payload path
set_max_delay $min_period -from [get_cells -hier {*hold_reg* *msg_reg*}] -to [get_cells -hier {*dst_data*}]
set_false_path -hold      -from [get_cells -hier {*hold_reg* *msg_reg*}] -to [get_cells -hier {*dst_data*}]

# 4. Async reset assertion on cdcforge_reset_sync (targets internal clear pins)
set_false_path -to [get_pins -hier {*u_rst_sync*/CLEAR}]
