// Behavioral PULP-compatible multi-stage synchronizer for cc_sync_wedge / cc_edge_detect
module tc_sync #(
    parameter int unsigned Stages = 2
) (
    input  logic clk_i,
    input  logic rst_ni,
    input  logic serial_i,
    output logic serial_o
);
    logic [Stages-1:0] reg_q;

    always_ff @(posedge clk_i or negedge rst_ni) begin
        if (!rst_ni) begin
            reg_q <= '0;
        end else begin
            if (Stages > 1) begin
                reg_q <= {reg_q[Stages-2:0], serial_i};
            end else begin
                reg_q[0] <= serial_i;
            end
        end
    end

    assign serial_o = reg_q[Stages-1];
endmodule
