// 8-bit unsigned registered divider for Cameo.Formal functional verification showcase
module divider_rtl (
    input  logic       clk,
    input  logic       rst,
    input  logic       valid_in,
    input  logic [7:0] num,
    input  logic [7:0] den,
    output logic       valid_out,
    output logic [7:0] quot,
    output logic [7:0] rem
);
    always_ff @(posedge clk) begin
        if (rst) begin
            valid_out <= 1'b0;
            quot      <= 8'd0;
            rem       <= 8'd0;
        end else if (valid_in && den != 8'd0) begin
            valid_out <= 1'b1;
            quot      <= num / den;
            rem       <= num % den;
        end else begin
            valid_out <= 1'b0;
        end
    end
endmodule
