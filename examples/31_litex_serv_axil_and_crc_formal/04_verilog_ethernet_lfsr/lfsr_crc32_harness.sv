// Non-invasive formal equivalence harness around upstream
// alexforencich/verilog-ethernet `lfsr.v` configured for IEEE 802.3 Ethernet CRC32
// (LFSR_WIDTH=32, LFSR_POLY=32'h04C11DB7, GALOIS, REVERSE=1, DATA_WIDTH=8).
// Proves bit-exact equivalence between the parallel unrolled matrix implementation
// and the textbook 8-step bit-serial IEEE 802.3 CRC32 reference across all 2^40 inputs.
`timescale 1ns / 1ps
module lfsr_crc32_harness (
    input  logic [7:0]  data_in,
    input  logic [31:0] state_in,
    output logic [31:0] dut_state_out,
    output logic [31:0] ref_state_out
);
    // 1. Upstream parallel unrolled Ethernet CRC32
    lfsr #(
        .LFSR_WIDTH(32),
        .LFSR_POLY(32'h04C11DB7),
        .LFSR_CONFIG("GALOIS"),
        .LFSR_FEED_FORWARD(0),
        .REVERSE(1),
        .DATA_WIDTH(8),
        .STYLE("AUTO")
    ) u_dut (
        .data_in(data_in),
        .state_in(state_in),
        .data_out(),
        .state_out(dut_state_out)
    );

    // 2. Textbook bit-serial IEEE 802.3 Ethernet CRC32 reference (LSB-first, poly 0xEDB88320)
    logic [31:0] crc;
    always_comb begin
        crc = state_in;
        for (int i = 0; i < 8; i = i + 1) begin
            if (crc[0] ^ data_in[i])
                crc = (crc >> 1) ^ 32'hEDB88320;
            else
                crc = (crc >> 1);
        end
        ref_state_out = crc;
    end
endmodule
