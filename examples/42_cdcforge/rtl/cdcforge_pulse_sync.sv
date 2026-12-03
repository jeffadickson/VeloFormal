// =============================================================================
// CDCForge — Closed-Loop Toggle Pulse Synchronizer (Cummings SNUG 2008 §5.2)
// =============================================================================
// Transfers single-cycle pulses between arbitrary asynchronous clock domains
// (fast->slow OR slow->fast) with zero pulse loss:
//   1. Source accepts `src_pulse` when `!src_busy` and toggles `src_toggle`.
//   2. `src_toggle` crosses via `cdcforge_sync_ff` to `dst_clk`.
//   3. Destination edge-detects `dst_toggle_sync ^ dst_toggle_d` -> 1-cycle `dst_pulse`.
//   4. `dst_toggle_sync` feeds back via `cdcforge_sync_ff` to `src_clk` (`src_ack_sync`).
//   5. `src_busy = src_toggle ^ src_ack_sync` guarantees no second pulse is
//      launched until the destination has safely observed the first toggle.
// =============================================================================
module cdcforge_pulse_sync #(
    parameter int    STAGES = 2,
    parameter string VENDOR = "GENERIC"
) (
    input  logic src_clk,
    input  logic src_rst_n,
    input  logic src_pulse,
    output logic src_busy,

    input  logic dst_clk,
    input  logic dst_rst_n,
    output logic dst_pulse
);
    logic src_toggle = 1'b0;
    logic src_ack_sync;
    logic dst_toggle_sync;
    logic dst_toggle_d = 1'b0;

    assign src_busy = src_toggle ^ src_ack_sync;

    always_ff @(posedge src_clk or negedge src_rst_n) begin
        if (!src_rst_n) begin
            src_toggle <= 1'b0;
        end else if (src_pulse && !src_busy) begin
            src_toggle <= ~src_toggle;
        end
    end

    // Forward crossing: src_clk -> dst_clk
    cdcforge_sync_ff #(
        .WIDTH    (1),
        .STAGES   (STAGES),
        .INIT_VAL (1'b0),
        .VENDOR   (VENDOR)
    ) u_fwd_sync (
        .dst_clk   (dst_clk),
        .dst_rst_n (dst_rst_n),
        .d_async   (src_toggle),
        .q_sync    (dst_toggle_sync)
    );

    always_ff @(posedge dst_clk or negedge dst_rst_n) begin
        if (!dst_rst_n) begin
            dst_toggle_d <= 1'b0;
            dst_pulse    <= 1'b0;
        end else begin
            dst_toggle_d <= dst_toggle_sync;
            dst_pulse    <= dst_toggle_sync ^ dst_toggle_d;
        end
    end

    // Feedback ack crossing: dst_clk -> src_clk
    cdcforge_sync_ff #(
        .WIDTH    (1),
        .STAGES   (STAGES),
        .INIT_VAL (1'b0),
        .VENDOR   (VENDOR)
    ) u_ack_sync (
        .dst_clk   (src_clk),
        .dst_rst_n (src_rst_n),
        .d_async   (dst_toggle_sync),
        .q_sync    (src_ack_sync)
    );
endmodule
