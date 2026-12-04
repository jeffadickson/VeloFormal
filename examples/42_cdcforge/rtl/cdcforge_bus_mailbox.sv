// =============================================================================
// CDCForge — Backpressured Ready/Valid CDC Bus Mailbox
// =============================================================================
// Transfers bus transactions (AXI-Stream / CSR / command words) across clock
// domains with full downstream backpressure (`dst_ready`):
//   - Source latches `src_data` into `msg_reg` on `src_valid && src_ready` and
//     toggles `src_req_tog`. `src_ready` stays LOW until destination has both
//     captured AND handed off the word to downstream (`dst_valid && dst_ready`).
//   - Destination presents `dst_valid = 1` and holds `dst_valid` & `dst_data`
//     strictly stable while `!dst_ready` (AXI-Stream / ready-valid rule).
//   - Only after `dst_valid && dst_ready` does destination toggle `dst_ack_tog`
//     back to `src_clk`, releasing `src_ready` for the next bus message.
// =============================================================================
module cdcforge_bus_mailbox #(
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
    input  logic              dst_ready,
    output logic [DATA_W-1:0] dst_data
);
    logic [DATA_W-1:0] msg_reg;
    logic              src_req_tog;
    logic              src_ack_sync;

    logic              dst_req_sync;
    logic              dst_ack_tog;
    logic              dst_pending;

    // Gate src_ready with src_rst_n so AXI-Stream masters see backpressure during reset
    assign src_ready = src_rst_n && ~(src_req_tog ^ src_ack_sync);

`ifdef FORMAL
    initial begin
        src_req_tog = 1'b0;
        msg_reg     = '0;
        dst_valid   = 1'b0;
        dst_data    = '0;
        dst_ack_tog = 1'b0;
    end
`endif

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
            msg_reg <= src_data;
        end
    end

    // Forward request toggle: src_clk -> dst_clk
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

    assign dst_pending = dst_req_sync ^ dst_ack_tog;

    // Destination ready/valid FSM:
    //   - When `!dst_valid && dst_pending`, capture stable `msg_reg` into `dst_data`
    //     and assert `dst_valid`.
    //   - Hold `dst_valid` and `dst_data` stable until `dst_ready` is asserted.
    //   - On `dst_valid && dst_ready`, clear `dst_valid` and toggle `dst_ack_tog`
    //     so source knows `msg_reg` is free for the next transaction.
    always_ff @(posedge dst_clk or negedge dst_rst_n) begin
        if (!dst_rst_n) begin
            dst_valid   <= 1'b0;
            dst_data    <= '0;
            dst_ack_tog <= 1'b0;
        end else if (!dst_valid) begin
            if (dst_pending) begin
                dst_valid <= 1'b1;
                dst_data  <= msg_reg;
            end
        end else if (dst_ready) begin
            dst_valid   <= 1'b0;
            dst_ack_tog <= dst_req_sync;
        end
    end

    // Feedback acknowledge toggle: dst_clk -> src_clk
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
