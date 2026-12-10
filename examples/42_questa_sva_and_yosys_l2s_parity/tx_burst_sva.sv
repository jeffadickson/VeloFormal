// Example 42a: Burst Transaction Controller showcasing IEEE 1800 SVA parity across all 3 `vfe` frontends:
// - `throughout` (`req |-> (busy throughout (##2 ack))`)
// - `accept_on` / `reject_on` / `sync_accept_on` / `sync_reject_on`
// - `first_match`, `intersect`, `within`, `#-#` / `#=#` (`followed_by`)
// - Multi-step consequent sequences (`req |-> ##1 mid ##1 ack`)
// - Reversed async reset sensitivity `@(negedge rst_n or posedge clk)` with inverted `if (rst_n) ... else ...`
module tx_burst_sva (
    input  logic       clk,
    input  logic       rst_n,
    input  logic       req,
    output logic       busy,
    output logic       mid,
    output logic       ack,
    output logic       err,
    output logic [1:0] state
);
    localparam logic [1:0] S_IDLE = 2'd0;
    localparam logic [1:0] S_MID  = 2'd1;
    localparam logic [1:0] S_ACK  = 2'd2;

    always_ff @(negedge rst_n or posedge clk) begin
        if (rst_n) begin
            case (state)
                S_IDLE: if (req) state <= S_MID;
                S_MID:  state <= S_ACK;
                S_ACK:  state <= S_IDLE;
                default: state <= S_IDLE;
            endcase
        end else begin
            state <= S_IDLE;
        end
    end

    assign busy = (state == S_IDLE && req) || (state == S_MID) || (state == S_ACK);
    assign mid  = (state == S_MID);
    assign ack  = (state == S_ACK);
    assign err  = (state == 2'd3);

`ifdef FORMAL
    // Initialize cleanly via reset on cycle 0, and keep rst_n high during active bursts for clean protocol check.
    initial assume (!rst_n);

    // 1. Multi-step consequent: starting an idle request guarantees `mid` at t+1 AND `ack` at t+2!
    ap_multistep: assert property (
        @(posedge clk) disable iff (!rst_n)
        (state == S_IDLE && req) |-> ##1 mid ##1 ack
    );

    // 2. `throughout`: `busy` stays asserted on EVERY cycle from trigger through `##2 ack`!
    ap_throughout: assert property (
        @(posedge clk) disable iff (!rst_n)
        (state == S_IDLE && req) |-> (busy throughout (##2 ack))
    );

    // 3. `accept_on` / `sync_accept_on`: reset immediately accepts in-flight properties.
    ap_accept_on: assert property (
        @(posedge clk)
        accept_on(!rst_n) ((state == S_MID) |=> ack)
    );
    ap_sync_accept_on: assert property (
        @(posedge clk)
        sync_accept_on(!rst_n) ((state == S_ACK) |=> (state == S_IDLE))
    );

    // 4. `reject_on` / `sync_reject_on`: illegal state `err` must never occur.
    ap_reject_on: assert property (
        @(posedge clk) disable iff (!rst_n)
        reject_on(err) (state != 2'd3)
    );
    ap_sync_reject_on: assert property (
        @(posedge clk) disable iff (!rst_n)
        sync_reject_on(err) (!err)
    );

    // 5. `first_match`, `intersect`, `within`, and `#-#` / `#=#` (`followed_by`).
    ap_first_match: assert property (
        @(posedge clk) disable iff (!rst_n)
        first_match((state == S_IDLE && req) ##1 mid) |=> ack
    );
    ap_intersect: assert property (
        @(posedge clk) disable iff (!rst_n)
        (state == S_MID) |-> (busy intersect mid)
    );
    ap_within: assert property (
        @(posedge clk) disable iff (!rst_n)
        (state == S_ACK) |-> (ack within busy)
    );
    ap_followed_by: assert property (
        @(posedge clk) disable iff (!rst_n)
        (state == S_MID) #=# ack
    );

    // Cover a complete burst transaction reaching `ack`.
    cp_burst_ack: cover property (@(posedge clk) disable iff (!rst_n) ack);
`endif
endmodule
