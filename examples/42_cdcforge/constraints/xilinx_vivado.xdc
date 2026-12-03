# =============================================================================
# CDCForge — AMD / Xilinx Vivado XDC Constraints (UG903 / UG912 / UG949)
# =============================================================================
# Scoped to CDCForge synchronizers (`VENDOR = "XILINX"`).
# Replace `$SRC_CLK_PERIOD` / `$DST_CLK_PERIOD` with your design's clock periods.
#
# 1. `ASYNC_REG = "TRUE"` is already embedded in RTL on `sync_pipe` registers,
#    packing all stages into the same CLB/SLICE for optimal MTBF and preventing
#    SRL inference or retiming.
# 2. Bound the asynchronous crossing datapath (NOT `set_false_path` for Gray
#    buses / MCP handshakes — per Xilinx UG903 & Cummings SNUG 2008, bound skew
#    to <= 1× min(src_period, dst_period) using `-datapath_only`).

set min_period 5.0

# Gray-code & single-bit synchronizer input paths (cdcforge_sync_ff)
set_max_delay -datapath_only -from [all_registers] \
    -to [get_cells -hier -filter {NAME =~ *u_*sync*/gen_xilinx.sync_pipe_reg[0]*}] $min_period

# Multi-bit Gray-code bus skew bound (prevents >1 cycle skew between Gray bits)
set_bus_skew -from [all_registers] \
    -to [get_cells -hier -filter {NAME =~ *u_sync_*2*/gen_xilinx.sync_pipe_reg[0]*}] [expr {$min_period * 0.8}]

# MCP / Bus Mailbox stable data capture paths (`hold_reg` / `msg_reg` -> `dst_data`)
set_max_delay -datapath_only -from [get_cells -hier -filter {NAME =~ *hold_reg* || NAME =~ *msg_reg*}] \
    -to [get_cells -hier -filter {NAME =~ *dst_data_reg*}] $min_period

# Async reset synchronizer recovery path (`cdcforge_reset_sync`)
set_false_path -through [get_pins -hier -filter {NAME =~ *u_rst_sync*/gen_xilinx.sync_pipe_reg*/CLR}]
