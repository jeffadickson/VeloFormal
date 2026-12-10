// Example 42b: Buggy Burst Controller — `busy` drops during `S_MID` (cycle t+1).
// Caught by `busy throughout (##2 ack)`!
module tx_burst_sva_buggy (
    input  logic       clk,
    input  logic       rst_n,
    input  logic       req,
    output logic       busy,
    output logic       mid,
    output logic       ack,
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

    // BUG: `busy` drops to 0 on S_MID (t+1), even though it is 1 on S_IDLE+req (t) and S_ACK (t+2)!
    assign busy = (state == S_IDLE && req) || (state == S_ACK);
    assign mid  = (state == S_MID);
    assign ack  = (state == S_ACK);

`ifdef FORMAL
    initial assume (!rst_n);
    ap_throughout_catches_bug: assert property (
        @(posedge clk) disable iff (!rst_n)
        (state == S_IDLE && req) |-> (busy throughout (##2 ack))
    );
`endif
endmodule
