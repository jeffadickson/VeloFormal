// Example 42d: Bit-accurate shift X-propagation & IEEE 1800 div-by-zero X-generation demo.
// - `aligned_lsb` shifts an uninitialized register left by 2: bit 0 is cleanly 0 (X-FREE!).
// - `quot_out` divides by unconstrained `divisor`: division by 0 produces an X-LEAK!
module xcheck_alu_shift (
    input  logic       clk,
    input  logic [3:0] data_in,
    input  logic [3:0] divisor,
    output logic       aligned_lsb,
    output logic [3:0] quot_out
);
    logic [3:0] uninit_reg;
    always_ff @(posedge clk) begin
        uninit_reg <= data_in;
    end

    wire [3:0] shifted = uninit_reg << 2;
    assign aligned_lsb = shifted[0];
    assign quot_out    = data_in / divisor;
endmodule
