# =============================================================================
# CDCForge — Microchip / Actel / Microsemi Libero SoC SDC Constraints
# (PolarFire, PolarFire SoC, SmartFusion2, IGLOO2, RTG4)
# =============================================================================
# Scoped to CDCForge synchronizers (`VENDOR = "ACTEL"`).
# RTL embeds `(* syn_preserve = 1, syn_keep = 1, syn_srlstyle = "registers" *)`
# for Synplify Pro so synchronizer flip-flops are never merged or retimed.
# Note: For radiation-tolerant RTG4 / high-MTBF PolarFire designs, set STAGES=3.

set min_period 10.0

# Bound CDC crossing datapath (Libero v2024.2+ supports `-ignore_clock_latency`)
set_max_delay $min_period -from [get_clocks src_clk] \
    -to [get_cells -hier *gen_actel.sync_pipe*0*]

set_max_delay $min_period -from [get_clocks dst_clk] \
    -to [get_cells -hier *u_ack_sync*gen_actel.sync_pipe*0*]

# MCP / Bus Mailbox held payload transfer
set_max_delay $min_period -from [get_cells -hier {*hold_reg* *msg_reg*}] \
    -to [get_cells -hier *dst_data*]

# Asynchronous reset assertion into reset bridge
set_false_path -through [get_pins -hier *u_rst_sync*/*ALn*]
