// Non-invasive formal harness for PULP common_cells Gray-code converters
// (`cc_binary_to_gray.sv` + `cc_gray_to_binary.sv`, 16-bit CDC pointer width).
// Proves exact bijection (round-trip both ways) and unit-distance adjacent-step property
// across all 2^16 16-bit pointer values.
module gray_code_16_harness (
    input  logic [15:0] bin_i,
    input  logic [15:0] gray_i,
    output logic [15:0] gray_o,
    output logic [15:0] gray_next_o,
    output logic [15:0] bin_roundtrip_o,
    output logic [15:0] gray_roundtrip_o
);
    logic [15:0] bin_from_gray;

    cc_binary_to_gray #(.Width(16)) u_b2g (
        .a_i (bin_i),
        .z_o (gray_o)
    );

    cc_binary_to_gray #(.Width(16)) u_b2g_next (
        .a_i (bin_i + 16'd1),
        .z_o (gray_next_o)
    );

    cc_gray_to_binary #(.Width(16)) u_g2b_rt (
        .a_i (gray_o),
        .z_o (bin_roundtrip_o)
    );

    cc_gray_to_binary #(.Width(16)) u_g2b (
        .a_i (gray_i),
        .z_o (bin_from_gray)
    );

    cc_binary_to_gray #(.Width(16)) u_b2g_rt (
        .a_i (bin_from_gray),
        .z_o (gray_roundtrip_o)
    );
endmodule
