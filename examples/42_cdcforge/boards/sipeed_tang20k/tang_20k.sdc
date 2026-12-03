# =============================================================================
# CDCForge — Sipeed Tang 20K Gowin EDA Timing Constraints (SDC)
# =============================================================================
# 3 unrelated/coprime clock domains on GW2AR-18 / GW2A-18:
#   - sys_clk (clk_a): 27.000 MHz (37.037 ns)
#   - clk_b (rPLL #1): 37.125 MHz (26.936 ns)
#   - clk_c (rPLL #2): 59.400 MHz (16.835 ns)

create_clock -name clk_a -period 37.037 [get_ports {sys_clk}]
create_clock -name clk_b -period 26.936 [get_nets {clk_b}]
create_clock -name clk_c -period 16.835 [get_nets {clk_c}]

set_clock_groups -asynchronous -group [get_clocks {clk_a}] \
                               -group [get_clocks {clk_b}] \
                               -group [get_clocks {clk_c}]

# Bound asynchronous crossing entry paths to <= 1x fastest clock period (16.8 ns)
set_max_delay 16.0 -from [all_registers] \
    -to [get_cells -hier {*gen_gowin.sync_pipe_0*}]

# CRITICAL GOWIN MTBF CONSTRAINT:
# Gowin has no Xilinx-style `ASYNC_REG` placement attribute, so this tight
# 1.5 ns inter-stage `set_max_delay` forces Gowin P&R to place stage 0 and
# stage 1 of every `cdcforge_sync_ff` in the same/adjacent CFU slice!
set_max_delay 1.5 -from [get_cells -hier {*gen_gowin.sync_pipe_0*}] \
                  -to   [get_cells -hier {*gen_gowin.sync_pipe_1*}]

# MCP / Bus Mailbox stable held-payload paths
set_max_delay 16.0 -from [get_cells -hier {*hold_reg* *msg_reg*}] \
                   -to   [get_cells -hier {*dst_data*}]
