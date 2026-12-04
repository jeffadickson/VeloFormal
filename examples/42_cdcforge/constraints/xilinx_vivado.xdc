# =============================================================================
# CDCForge — AMD / Xilinx Vivado XDC Constraints (7-Series, UltraScale+, Versal)
# =============================================================================
# References: UG903 (Using Constraints), UG912 (ASYNC_REG), UG949 (UltraFast)
#
# Usage (Recommended — Module-Scoped XDC per UG903):
#   Attach scoped XDC blocks with `read_xdc -ref <module>` so `-from` and `-to`
#   target each FIFO / Gray-sync / MCP instance independently (never lumping
#   multiple FIFOs into a single global `set_bus_skew`!).
#
# Note: `ASYNC_REG = "TRUE"` in `cdcforge_sync_ff.sv` automatically instructs
#       Vivado placer to pack `sync_s0`, `sync_s1`, `sync_s2` into the same SLICE.
#       DO NOT use `set_clock_groups -asynchronous` between clocks that carry
#       Gray-code buses or MCP payloads — it overrides `set_max_delay` & `set_bus_skew`!
# =============================================================================

# Replace with the minimum period (ns) of the faster clock at the crossing:
set min_period 4.0

# 1. Scoped to cdcforge_gray_sync (read_xdc -ref cdcforge_gray_sync):
#    Bound Gray-code skew to < 1 destination clock period so at most 1 bit changes.
set_max_delay -datapath_only \
    -from [get_cells -hier -filter {NAME =~ *src_gray_reg*}] \
    -to   [get_cells -hier -filter {NAME =~ *u_gray_sync*sync_s0_reg*}] \
    $min_period

set_bus_skew \
    -from [get_cells -hier -filter {NAME =~ *src_gray_reg*}] \
    -to   [get_cells -hier -filter {NAME =~ *u_gray_sync*sync_s0_reg*}] \
    [expr {$min_period * 0.8}]

# 2. Scoped to cdcforge_async_fifo / cdcforge_skid_buffer:
#    Bound both wptr->rclk and rptr->wclk Gray pointer crossings independently.
set_max_delay -datapath_only \
    -from [get_cells -hier -filter {NAME =~ *wptr_reg*}] \
    -to   [get_cells -hier -filter {NAME =~ *u_sync_w2r*sync_s0_reg*}] \
    $min_period

set_bus_skew \
    -from [get_cells -hier -filter {NAME =~ *wptr_reg*}] \
    -to   [get_cells -hier -filter {NAME =~ *u_sync_w2r*sync_s0_reg*}] \
    [expr {$min_period * 0.8}]

set_max_delay -datapath_only \
    -from [get_cells -hier -filter {NAME =~ *rptr_reg*}] \
    -to   [get_cells -hier -filter {NAME =~ *u_sync_r2w*sync_s0_reg*}] \
    $min_period

set_bus_skew \
    -from [get_cells -hier -filter {NAME =~ *rptr_reg*}] \
    -to   [get_cells -hier -filter {NAME =~ *u_sync_r2w*sync_s0_reg*}] \
    [expr {$min_period * 0.8}]

# 3. MCP & Bus Mailbox data payload arrival bound (data must beat req toggle sync):
set_max_delay -datapath_only \
    -from [get_cells -hier -filter {NAME =~ *hold_reg* || NAME =~ *msg_reg*}] \
    -to   [get_cells -hier -filter {NAME =~ *dst_data_reg*}] \
    $min_period

# 4. Async reset bridge (cdcforge_reset_sync): false-path async assertion pin only
set_false_path -to [get_pins -hier -filter {NAME =~ *u_rst_sync*sync_s*_reg*/CLR || NAME =~ *u_rst_sync*sync_s*_reg*/PRE}]
