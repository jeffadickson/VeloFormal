// Thin compositional verification harness instantiating unmodified ETH Zurich / OpenHW
// `cc_binary_to_gray` and `cc_gray_to_binary` to prove round-trip bijection and unit
// Hamming-distance Gray-code adjacency across all 16-bit values (including wrap-around).
module gray_roundtrip #(
    parameter int unsigned Width = 16
) (
    input  logic [Width-1:0] bin_i,
    output logic [Width-1:0] gray_o,
    output logic [Width-1:0] gray_next_o,
    output logic [Width-1:0] decoded_o
);
    wire [Width-1:0] bin_next = bin_i + Width'(1);

    cc_binary_to_gray #(.Width(Width)) u_enc (
        .a_i(bin_i),
        .z_o(gray_o)
    );

    cc_binary_to_gray #(.Width(Width)) u_enc_next (
        .a_i(bin_next),
        .z_o(gray_next_o)
    );

    cc_gray_to_binary #(.Width(Width)) u_dec (
        .a_i(gray_o),
        .z_o(decoded_o)
    );
endmodule
