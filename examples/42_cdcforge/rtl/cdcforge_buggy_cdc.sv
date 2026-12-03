// =============================================================================
// CDCForge — Deliberately Buggy CDC Reference (Negative Test)
// =============================================================================
// Violates TWO Cummings SNUG 2002/2008 rules so `veloformal cdc` catches both:
//   1. Unsynchronized direct clock-domain crossing (`src_bus` -> `dst_direct`).
//   2. Non-Gray binary counter (`bin_cnt`) crossing domains (multi-bit glitch).
// =============================================================================
module cdcforge_buggy_cdc (
    input  logic       src_clk,
    input  logic       src_rst_n,
    input  logic       src_inc,
    input  logic [3:0] src_in,

    input  logic       dst_clk,
    input  logic       dst_rst_n,
    output logic [3:0] dst_direct,
    output logic [3:0] dst_bin_sync
);
    logic [3:0] src_reg;
    logic [3:0] bin_cnt;
    logic [3:0] bin_s1, bin_s2;

    always_ff @(posedge src_clk or negedge src_rst_n) begin
        if (!src_rst_n) begin
            src_reg <= 4'd0;
            bin_cnt <= 4'd0;
        end else begin
            src_reg <= src_in;
            if (src_inc) bin_cnt <= bin_cnt + 4'd1;
        end
    end

    // BUG 1: Direct unsynchronized crossing from src_clk to dst_clk!
    // BUG 2: Binary counter (NOT Gray-coded) synchronized bit-by-bit!
    always_ff @(posedge dst_clk or negedge dst_rst_n) begin
        if (!dst_rst_n) begin
            dst_direct   <= 4'd0;
            bin_s1       <= 4'd0;
            bin_s2       <= 4'd0;
        end else begin
            dst_direct <= src_reg;
            bin_s1     <= bin_cnt;
            bin_s2     <= bin_s1;
        end
    end

    assign dst_bin_sync = bin_s2;
endmodule
