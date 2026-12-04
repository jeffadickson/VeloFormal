// =============================================================================
// CDCForge — Multi-Cycle Path (MCP) Register Synchronizer (Cummings SNUG 2008 §5.6)
// =============================================================================
// Safely transfers an arbitrary multi-bit register word across asynchronous
// clock domains without a FIFO:
//   1. When `src_valid && src_ready`, source latches `src_data` into `hold_reg`
//      and toggles `src_req_tog`. `src_ready` drops to 0 and `hold_reg` is
//      GUARANTEED stable until the destination acknowledges capture.
//   2. `src_req_tog` crosses via `cdcforge_sync_ff` to `dst_clk`.
//   3. Destination detects toggle edge (`dst_load = dst_req_sync ^ dst_ack_tog`),
//      samples the already-stable `hold_reg` into `dst_data`, pulses `dst_valid`,
//      and updates `dst_ack_tog <= dst_req_sync`.
//   4. `dst_ack_tog` crosses back via `cdcforge_sync_ff` to `src_clk`, releasing
//      `src_ready = !(src_req_tog ^ src_ack_sync)`.
// =============================================================================
module cdcforge_mcp_reg #(
    parameter int    DATA_W = 32,
    parameter int    STAGES = 2,
    parameter string VENDOR = "GENERIC"
) (
    input  logic              src_clk,
    input  logic              src_rst_n,
    input  logic              src_valid,
    output logic              src_ready,
    input  logic [DATA_W-1:0] src_data,

    input  logic              dst_clk,
    input  logic              dst_rst_n,
    output logic              dst_valid,
    output logic [DATA_W-1:0] dst_data
);
    logic [DATA_W-1:0] hold_reg;
    logic              src_req_tog;
    logic              src_ack_sync;

    logic              dst_req_sync;
    logic              dst_ack_tog;
    logic              dst_load;

    // Gate src_ready with src_rst_n so upstream masters see backpressure during reset
    assign src_ready = src_rst_n && ~(src_req_tog ^ src_ack_sync);

    always_ff @(posedge src_clk or negedge src_rst_n) begin
        if (!src_rst_n) begin
            src_req_tog <= 1'b0;
        end else if (src_valid && src_ready) begin
            src_req_tog <= ~src_req_tog;
        end
    end

    // Data-holding register intentionally has NO async reset (qualified by
    // src_req_tog handshake), eliminating multi-bit RDC paths into dst_data.
    always_ff @(posedge src_clk) begin
        if (src_valid && src_ready) begin
            hold_reg <= src_data;
        end
    end

    // Request toggle: src_clk -> dst_clk
    cdcforge_sync_ff #(
        .WIDTH    (1),
        .STAGES   (STAGES),
        .INIT_VAL (1'b0),
        .VENDOR   (VENDOR)
    ) u_req_sync (
        .dst_clk   (dst_clk),
        .dst_rst_n (dst_rst_n),
        .d_async   (src_req_tog),
        .q_sync    (dst_req_sync)
    );

    assign dst_load = dst_req_sync ^ dst_ack_tog;

    always_ff @(posedge dst_clk or negedge dst_rst_n) begin
        if (!dst_rst_n) begin
            dst_ack_tog <= 1'b0;
            dst_valid   <= 1'b0;
            dst_data    <= '0;
        end else begin
            dst_valid <= dst_load;
            if (dst_load) begin
                dst_data    <= hold_reg;
                dst_ack_tog <= dst_req_sync;
            end
        end
    end

    // Acknowledge toggle: dst_clk -> src_clk
    cdcforge_sync_ff #(
        .WIDTH    (1),
        .STAGES   (STAGES),
        .INIT_VAL (1'b0),
        .VENDOR   (VENDOR)
    ) u_ack_sync (
        .dst_clk   (src_clk),
        .dst_rst_n (src_rst_n),
        .d_async   (dst_ack_tog),
        .q_sync    (src_ack_sync)
    );
endmodule
