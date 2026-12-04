# =============================================================================
# CDCForge — Sipeed Tang 20K Multi-Clock Self-Test SDC (Gowin EDA)
# =============================================================================
# Clocks:
#   clk_a : 27.000 MHz (37.037 ns) — board crystal oscillator
#   clk_b : 37.125 MHz (26.936 ns) — rPLL #1 (11:8 coprime ratio to clk_a)
#   clk_c : 59.400 MHz (16.835 ns) — rPLL #2 (11:5 coprime ratio to clk_a)
#
# CRITICAL SDC RULE:
#   Do NOT use `set_clock_groups -asynchronous` across clk_a/clk_b/clk_c!
#   In Gowin Timing Analyzer, `set_clock_groups -asynchronous` overrides
#   `set_max_delay`, which would silently void our Gray-code skew and MCP
#   payload bounds. Instead, we bound every inter-clock CDC entry and payload
#   with `set_max_delay` paired with `set_false_path -hold`.
# =============================================================================

create_clock -name clk_a -period 37.037 [get_ports {sys_clk}]
create_generated_clock -name clk_b -source [get_ports {sys_clk}] -multiply_by 11 -divide_by 8 [get_pins {u_pll_b/CLKOUT}]
create_generated_clock -name clk_c -source [get_ports {sys_clk}] -multiply_by 11 -divide_by 5 [get_pins {u_pll_c/CLKOUT}]

# 1. Inter-clock CDC entry bounds (< fastest clock period = 16.0 ns) + hold false-path
set_max_delay 16.0 -from [get_clocks {clk_a clk_b clk_c}] -to [get_cells -hier {*sync_s0*}]
set_false_path -hold -from [get_clocks {clk_a clk_b clk_c}] -to [get_cells -hier {*sync_s0*}]

# 2. CRITICAL: Tight inter-stage routing constraint (1.5 ns) forces Gowin P&R
#    to co-locate sync_s0 -> sync_s1 (and sync_s1 -> sync_s2 if STAGES=3) in
#    adjacent CFUs, maximizing metastability resolution slack t_res & MTBF.
set_max_delay 1.5 -from [get_cells -hier {*sync_s0*}] -to [get_cells -hier {*sync_s1*}]
set_max_delay 1.5 -from [get_cells -hier {*sync_s1*}] -to [get_cells -hier {*sync_s2*}]

# 3. MCP, Bus Mailbox, Async FIFO RAM, and Skid Buffer multi-bit payload bounds
set_max_delay 16.0 -from [get_cells -hier {*hold_reg* *msg_reg* *slot*}] -to [get_cells -hier {*dst_data*}]
set_false_path -hold -from [get_cells -hier {*hold_reg* *msg_reg* *slot*}] -to [get_cells -hier {*dst_data*}]

set_max_delay 16.0 -from [get_cells -hier {*u_hop2_fifo*mem*}] -to [get_cells -hier {*u_hop3_mailbox*msg_reg*}]
set_false_path -hold -from [get_cells -hier {*u_hop2_fifo*mem*}] -to [get_cells -hier {*u_hop3_mailbox*msg_reg*}]

# 4. Async reset assertion paths on the 3 domain reset bridges
set_false_path -to [get_pins -hier {*u_rst_*/CLEAR}]
