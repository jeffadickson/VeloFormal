# =============================================================================
# CDCForge — Gowin EDA SDC Constraints (GW1N, GW2A, GW5A — SUG100 / UG286)
# =============================================================================
# Scoped to CDCForge synchronizers (`VENDOR = "GOWIN"`).
# RTL embeds `(* syn_preserve = 1, syn_keep = 1 *)` for GowinSynthesis so
# synchronizer stages are preserved and not merged into shift registers.

set min_period 10.0

# Bound source -> first synchronizer stage path
set_max_delay -from [get_clocks src_clk] \
    -to [get_cells -hier *gen_gowin.sync_pipe*0*] $min_period

set_max_delay -from [get_clocks dst_clk] \
    -to [get_cells -hier *u_ack_sync*gen_gowin.sync_pipe*0*] $min_period

# MCP / Bus Mailbox held data transfer
set_max_delay -from [get_cells -hier {*hold_reg* *msg_reg*}] \
    -to [get_cells -hier *dst_data*] $min_period

# Async reset bridge false path on asynchronous clear
set_false_path -from [get_ports arst_n] -to [get_cells -hier *u_rst_sync*]
