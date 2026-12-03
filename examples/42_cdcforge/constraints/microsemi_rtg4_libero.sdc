# =============================================================================
# CDCForge — Microsemi / Microchip RTG4 Space Rad-Tolerant Libero SoC SDC
# =============================================================================
# Target: RTG4 (built-in hardware TMR SLE flip-flops).
# Recommendation: Instantiate CDCForge with `.VENDOR("RTG4"), .STAGES(3)` for
# aerospace MTBF.
#
# Co-locating synchronizer FFs on RTG4:
#   RTG4 / Libero does NOT have an `ASYNC_REG` placement attribute like Xilinx.
#   Instead, apply a TIGHT inter-stage `set_max_delay` (1.5 ns) between
#   `sync_pipe[0]->sync_pipe[1]` and `sync_pipe[1]->sync_pipe[2]` so Libero's
#   timing-driven placer forces them into adjacent SLE clusters for maximum
#   metastability resolution slack.

set min_period 10.0

# 1. Bound asynchronous crossing entry to <= 1x min(T_src, T_dst)
set_max_delay $min_period -from [get_clocks src_clk] \
    -to [get_cells -hier *gen_rtg4.sync_pipe*0*]

# 2. Force adjacent SLE placement via tight inter-stage max_delay (maximizes MTBF)
set_max_delay 1.5 -from [get_cells -hier *gen_rtg4.sync_pipe*0*] \
    -to [get_cells -hier *gen_rtg4.sync_pipe*1*]
set_max_delay 1.5 -from [get_cells -hier *gen_rtg4.sync_pipe*1*] \
    -to [get_cells -hier *gen_rtg4.sync_pipe*2*]

# 3. MCP / Bus Mailbox held payload path
set_max_delay $min_period -from [get_cells -hier {*hold_reg* *msg_reg*}] \
    -to [get_cells -hier *dst_data*]

# 4. Reset bridge async clear
set_false_path -through [get_pins -hier *u_rst_sync*/*ALn*]
