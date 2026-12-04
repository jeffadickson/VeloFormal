// =============================================================================
// CDCForge — Registered Gray-Code Counter Synchronizer (Cummings SNUG 2002/2008)
// =============================================================================
// Safely transfers a monotonic counter across clock domains:
//   - Binary->Gray conversion is REGISTERED in `src_clk` BEFORE crossing
//     (Cummings Rule: never cross combinational Gray logic, which can glitch).
//   - Gray vector crosses via `cdcforge_sync_ff` (every adjacent step changes
//     exactly 1 bit, so sampling mid-transition yields either old or new value).
//   - Destination converts synchronized Gray back to binary.
// =============================================================================
module cdcforge_gray_sync #(
    parameter int    WIDTH  = 4,
    parameter int    STAGES = 2,
    parameter string VENDOR = "GENERIC"
) (
    input  logic             src_clk,
    input  logic             src_rst_n,
    input  logic             src_inc,
    output logic [WIDTH-1:0] src_bin,
    output logic [WIDTH-1:0] src_gray,

    input  logic             dst_clk,
    input  logic             dst_rst_n,
    output logic [WIDTH-1:0] dst_gray,
    output logic [WIDTH-1:0] dst_bin
);
    logic [WIDTH-1:0] bin_next;
    logic [WIDTH-1:0] gray_next;

    assign bin_next  = src_bin + WIDTH'(src_inc);
    assign gray_next = (bin_next >> 1) ^ bin_next;

`ifdef FORMAL
    initial begin
        src_bin  = '0;
        src_gray = '0;
    end
`endif

    // Cummings Rule: register Gray output in source domain before CDC crossing
    always_ff @(posedge src_clk or negedge src_rst_n) begin
        if (!src_rst_n) begin
            src_bin  <= '0;
            src_gray <= '0;
        end else begin
            src_bin  <= bin_next;
            src_gray <= gray_next;
        end
    end

    cdcforge_sync_ff #(
        .WIDTH    (WIDTH),
        .STAGES   (STAGES),
        .INIT_VAL ('0),
        .VENDOR   (VENDOR)
    ) u_gray_sync (
        .dst_clk   (dst_clk),
        .dst_rst_n (dst_rst_n),
        .d_async   (src_gray),
        .q_sync    (dst_gray)
    );

    // Gray-to-binary decode in destination domain
    always_comb begin
        dst_bin[WIDTH-1] = dst_gray[WIDTH-1];
        for (int i = WIDTH - 2; i >= 0; i--) begin
            dst_bin[i] = dst_bin[i+1] ^ dst_gray[i];
        end
    end
endmodule
