// =============================================================================
// CDCForge — Cummings Dual-Clock Asynchronous FIFO (SNUG San Jose 2002, Style #1)
// =============================================================================
// Classic Clifford Cummings asynchronous FIFO with:
//   - (ADDR_W + 1)-bit binary & registered Gray-coded read/write pointers
//   - Full condition:  MSBs inverted, lower bits equal
//                      wgray_next == {~wq2_rptr[AW:AW-1], wq2_rptr[AW-2:0]}
//   - Empty condition: rgray_next == rq2_wptr
//   - Dual-port memory with vendor RAM hints (Xilinx distributed/BRAM, Actel,
//     Lattice, Gowin) and vendor-attributed `cdcforge_sync_ff` pointer chains.
// =============================================================================
module cdcforge_async_fifo #(
    parameter int    DATA_W = 8,
    parameter int    ADDR_W = 3,  // Depth = 2^ADDR_W (min 2)
    parameter int    STAGES = 2,
    parameter string VENDOR = "GENERIC"
) (
    // Write clock domain
    input  logic              wclk,
    input  logic              wrst_n,
    input  logic              winc,
    input  logic [DATA_W-1:0] wdata,
    output logic              wfull,

    // Read clock domain
    input  logic              rclk,
    input  logic              rrst_n,
    input  logic              rinc,
    output logic [DATA_W-1:0] rdata,
    output logic              rempty
);
    localparam int DEPTH = 1 << ADDR_W;

    logic [ADDR_W:0] wbin, wbin_next;
    logic [ADDR_W:0] wptr, wgray_next;
    logic [ADDR_W:0] wq2_rptr;
    logic            wfull_val;

    logic [ADDR_W:0] rbin, rbin_next;
    logic [ADDR_W:0] rptr, rgray_next;
    logic [ADDR_W:0] rq2_wptr;
    logic            rempty_val;

    logic [ADDR_W-1:0] waddr;
    logic [ADDR_W-1:0] raddr;

    // Dual-port FIFO storage (distributed/LUTRAM on SRAM FPGAs; registers on RTG4/RTAX)
    (* ram_style = "distributed", syn_ramstyle = "registers" *)
    logic [DATA_W-1:0] mem [0:DEPTH-1];

    assign waddr = wbin[ADDR_W-1:0];
    assign raddr = rbin[ADDR_W-1:0];

`ifdef FORMAL
    initial begin
        wbin   = '0;
        wptr   = '0;
        wfull  = 1'b1;
        rbin   = '0;
        rptr   = '0;
        rempty = 1'b1;
    end
`endif

    always_ff @(posedge wclk) begin
        if (winc && !wfull) begin
            mem[waddr] <= wdata;
        end
    end

    assign rdata = mem[raddr];

    // Write pointer & full flag logic (Cummings SNUG 2002 §5.4)
    assign wbin_next  = wbin + {{ADDR_W{1'b0}}, (winc && !wfull)};
    assign wgray_next = (wbin_next >> 1) ^ wbin_next;

    generate
        if (ADDR_W == 1) begin : gen_full_aw1
            assign wfull_val = (wgray_next == ~wq2_rptr);
        end else begin : gen_full_awn
            assign wfull_val = (wgray_next == {~wq2_rptr[ADDR_W:ADDR_W-1], wq2_rptr[ADDR_W-2:0]});
        end
    endgenerate

    always_ff @(posedge wclk or negedge wrst_n) begin
        if (!wrst_n) begin
            wbin  <= '0;
            wptr  <= '0;
            wfull <= 1'b1; // Backpressure upstream during reset
        end else begin
            wbin  <= wbin_next;
            wptr  <= wgray_next;
            wfull <= wfull_val;
        end
    end

    // Read pointer & empty flag logic (Cummings SNUG 2002 §5.3)
    assign rbin_next  = rbin + {{ADDR_W{1'b0}}, (rinc && !rempty)};
    assign rgray_next = (rbin_next >> 1) ^ rbin_next;
    assign rempty_val = (rgray_next == rq2_wptr);

    always_ff @(posedge rclk or negedge rrst_n) begin
        if (!rrst_n) begin
            rbin   <= '0;
            rptr   <= '0;
            rempty <= 1'b1;
        end else begin
            rbin   <= rbin_next;
            rptr   <= rgray_next;
            rempty <= rempty_val;
        end
    end

    // Synchronize write Gray pointer into read clock domain
    cdcforge_sync_ff #(
        .WIDTH    (ADDR_W + 1),
        .STAGES   (STAGES),
        .INIT_VAL ('0),
        .VENDOR   (VENDOR)
    ) u_sync_w2r (
        .dst_clk   (rclk),
        .dst_rst_n (rrst_n),
        .d_async   (wptr),
        .q_sync    (rq2_wptr)
    );

    // Synchronize read Gray pointer into write clock domain
    cdcforge_sync_ff #(
        .WIDTH    (ADDR_W + 1),
        .STAGES   (STAGES),
        .INIT_VAL ('0),
        .VENDOR   (VENDOR)
    ) u_sync_r2w (
        .dst_clk   (wclk),
        .dst_rst_n (wrst_n),
        .d_async   (rptr),
        .q_sync    (wq2_rptr)
    );
endmodule
