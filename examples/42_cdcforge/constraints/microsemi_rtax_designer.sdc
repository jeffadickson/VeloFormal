# =============================================================================
# CDCForge — Microsemi / Actel RTAX-S / RTAX-SL Space Antifuse Designer SDC
# =============================================================================
# Target: RTAX250S / RTAX1000S / RTAX2000S / RTAX4000S (antifuse, built-in
# hardware TMR R-cells).
#
# Critical RTAX Space-Flight Rules:
#   1. RTL marks `sync_pipe` with `(* syn_preserve = 1, syn_keep = 1,
#      syn_radhardlevel = "none" *)` so Synplify Pro uses RTAX's built-in
#      R-cell TMR without inserting soft-TMR triplication on metastability
#      stage 0 (which could split across voters during a metastable event).
#   2. Use `.VENDOR("RTAX"), .STAGES(3)` for high-reliability space flight.
#   3. RTAX Designer does not have an `ASYNC_REG` attribute: apply a tight
#      inter-stage `set_max_delay` (2.0 ns) between adjacent synchronizer stages
#      (plus optional PDC `create_region` / `assign_region`) to force R-cells
#      into adjacent VersaTile columns.

set min_period 20.0

# 1. Asynchronous entry path bound
set_max_delay $min_period -from [get_clocks src_clk] \
    -to [get_cells -hier *gen_rtax.sync_pipe*0*]

# 2. Tight inter-stage delay forces adjacent R-cell placement (maximizes MTBF)
set_max_delay 2.0 -from [get_cells -hier *gen_rtax.sync_pipe*0*] \
    -to [get_cells -hier *gen_rtax.sync_pipe*1*]
set_max_delay 2.0 -from [get_cells -hier *gen_rtax.sync_pipe*1*] \
    -to [get_cells -hier *gen_rtax.sync_pipe*2*]

# 3. MCP / Bus Mailbox held payload path
set_max_delay $min_period -from [get_cells -hier {*hold_reg* *msg_reg*}] \
    -to [get_cells -hier *dst_data*]
