// =============================================================================
// CDCForge — Async-Assert, Sync-Deassert Reset Bridge (Cummings SNUG 2003/2008)
// =============================================================================
// Safely synchronizes an asynchronous active-low reset (`arst_n`) into `dst_clk`
// so assertion is immediate (async) and deassertion is glitch-free and metasta-
// bility-hardened across `STAGES` flip-flops (default 2; use 3 for RTG4/high-MTBF).
// =============================================================================
module cdcforge_reset_sync #(
    parameter int    STAGES = 2,
    parameter string VENDOR = "GENERIC"
) (
    input  logic dst_clk,
    input  logic arst_n,
    output logic srst_n
);
    cdcforge_sync_ff #(
        .WIDTH    (1),
        .STAGES   (STAGES),
        .INIT_VAL (1'b0),
        .VENDOR   (VENDOR)
    ) u_rst_sync (
        .dst_clk   (dst_clk),
        .dst_rst_n (arst_n),
        .d_async   (1'b1),
        .q_sync    (srst_n)
    );
endmodule
