// Non-invasive formal wrapper around upstream OpenTitan
// prim_secded_hamming_39_32_enc + prim_secded_hamming_39_32_dec
// (zero edits to upstream RTL).
module secded_39_32_harness (
    input  logic [31:0] data_i,
    input  logic [38:0] err_mask,
    output logic [38:0] encoded_o,
    output logic [31:0] data_o,
    output logic [6:0]  syndrome_o,
    output logic [1:0]  err_o
);
    logic [38:0] corrupted;

    prim_secded_hamming_39_32_enc u_enc (
        .data_i (data_i),
        .data_o (encoded_o)
    );

    assign corrupted = encoded_o ^ err_mask;

    prim_secded_hamming_39_32_dec u_dec (
        .data_i     (corrupted),
        .data_o     (data_o),
        .syndrome_o (syndrome_o),
        .err_o      (err_o)
    );
endmodule
