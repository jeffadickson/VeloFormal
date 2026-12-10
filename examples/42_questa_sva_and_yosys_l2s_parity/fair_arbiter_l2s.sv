// Example 42c: Alternating-fairness 2-way arbiter with an unrelated 16-bit telemetry datapath.
// Demonstrates COI-pruned Biere Liveness-to-Safety (`l2s`) proving unbounded liveness in `.sby`
// `mode live` without getting bogged down by unrelated datapath registers!
module fair_arbiter_l2s (
    input  logic        clk,
    input  logic        pause,
    input  logic [1:0]  req,
    output logic [1:0]  gnt,
    output logic [15:0] telemetry_acc
);
    logic        turn = 1'b0;
    logic [15:0] acc  = 16'd0;

    always_ff @(posedge clk) begin
        // Unrelated wide datapath register (pruned out of l2s state_eq by COI pruning!)
        acc <= acc + 16'd7;
        if (!pause) begin
            turn <= ~turn;
        end
    end

    assign gnt[0]        = !pause && req[0] && (!turn || !req[1]);
    assign gnt[1]        = !pause && req[1] && (turn  || !req[0]);
    assign telemetry_acc = acc;

`ifdef FORMAL
    // Mutual exclusion safety invariant.
    always_comb assert (!(gnt[0] && gnt[1]));

    // Fairness: `pause` cannot stay asserted forever.
    assume property (@(posedge clk) s_eventually !pause);

    // Liveness: any persistent request on channel 0 or channel 1 is eventually granted!
    ap_live_0: assert property (@(posedge clk) req[0] |-> s_eventually (!req[0] || gnt[0]));
    ap_live_1: assert property (@(posedge clk) req[1] |-> s_eventually (!req[1] || gnt[1]));

    // Cover both channels receiving grants.
    cp_gnt0: cover property (@(posedge clk) gnt[0]);
    cp_gnt1: cover property (@(posedge clk) gnt[1]);
`endif
endmodule
