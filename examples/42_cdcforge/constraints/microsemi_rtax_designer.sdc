# =============================================================================
# CDCForge — Microsemi / Actel RTAX-S/SL Rad-Hard Antifuse SDC (Designer)
# =============================================================================
# RTAX-S/SL Architecture Notes:
#   - 150nm rad-hard antifuse FPGA with built-in silicon TMR R-cells.
#   - RTL sets `syn_radhardlevel="none"` on `sync_s*` so Synplify does NOT add
#     soft-TMR voters on metastability stage 0 (voter-split hazard).
#   - Verify in Designer post-synthesis report that all `sync_s*` registers map
#     to hardware-TMR R-cells (`DFC1*`), NOT unhardened C-cells.
#   - Inter-stage budget: `3.0 ns` accounts for RTAX R-cell t_co + t_su (~1.35 ns
#     at worst-case military/space PVT) + local adjacent R-cell routing. Combine
#     with Designer PDC cluster/region placement (`create_region` / `assign_region`)
#     for deterministic adjacent R-cell co-location.
# =============================================================================

set min_period 10.0

# 1. Inter-clock CDC entry (both directions: src_clk <-> dst_clk)
set_max_delay $min_period -from [get_clocks src_clk] -to [get_cells -hier {*sync_s0*}]
set_false_path -hold      -from [get_clocks src_clk] -to [get_cells -hier {*sync_s0*}]

set_max_delay $min_period -from [get_clocks dst_clk] -to [get_cells -hier {*u_ack_sync*sync_s0* *u_sync_r2w*sync_s0*}]
set_false_path -hold      -from [get_clocks dst_clk] -to [get_cells -hier {*u_ack_sync*sync_s0* *u_sync_r2w*sync_s0*}]

# 2. CRITICAL: Tight inter-stage constraints force adjacent R-cell placement
set_max_delay 3.0 -from [get_cells -hier {*sync_s0*}] -to [get_cells -hier {*sync_s1*}]
set_max_delay 3.0 -from [get_cells -hier {*sync_s1*}] -to [get_cells -hier {*sync_s2*}]

# 3. MCP / Bus Mailbox payload path
set_max_delay $min_period -from [get_cells -hier {*hold_reg* *msg_reg*}] -to [get_cells -hier {*dst_data*}]
set_false_path -hold      -from [get_cells -hier {*hold_reg* *msg_reg*}] -to [get_cells -hier {*dst_data*}]

# 4. Async reset assertion on cdcforge_reset_sync (RTAX R-cell CLR pin)
set_false_path -to [get_pins -hier {*u_rst_sync*/CLR}]
