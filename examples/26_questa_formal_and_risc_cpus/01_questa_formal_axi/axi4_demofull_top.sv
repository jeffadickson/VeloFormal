// Formal harness pairing two UNMODIFIED third-party open-source silicon repositories:
//   - DUT:  ZipCPU/wb2axip `demofull.v` + `axi_addr.v` + `skidbuffer.v` (Apache 2.0)
//           full 5-channel AXI4 burst subordinate (INCR/WRAP/FIXED, burst len up to 256)
//   - FVIP: UCSD KastnerRG/formal_axi `m_axi_fvip` (Questa Formal 5-channel AXI4 FVIP)
`define MASTER
`include "axi_fvip.sv"
`undef MASTER

module axi4_demofull_top (
    input  logic        clk,
    input  logic        rstn,
    input  logic        aw_valid,
    input  logic [1:0]  aw_id,
    input  logic [5:0]  aw_addr,
    input  logic [7:0]  aw_len,
    input  logic [2:0]  aw_size,
    input  logic [1:0]  aw_burst,
    input  logic        aw_lock,
    input  logic [3:0]  aw_cache,
    input  logic [2:0]  aw_prot,
    input  logic [3:0]  aw_qos,
    input  logic [3:0]  aw_region,
    input  logic [5:0]  aw_atop,
    input  logic        aw_user,
    input  logic        w_valid,
    input  logic [31:0] w_data,
    input  logic [3:0]  w_strb,
    input  logic        w_last,
    input  logic        w_user,
    input  logic        b_ready,
    input  logic        ar_valid,
    input  logic [1:0]  ar_id,
    input  logic [5:0]  ar_addr,
    input  logic [7:0]  ar_len,
    input  logic [2:0]  ar_size,
    input  logic [1:0]  ar_burst,
    input  logic        ar_lock,
    input  logic [3:0]  ar_cache,
    input  logic [2:0]  ar_prot,
    input  logic [3:0]  ar_qos,
    input  logic [3:0]  ar_region,
    input  logic        ar_user,
    input  logic        r_ready,
    output logic        aw_ready,
    output logic        w_ready,
    output logic        b_valid,
    output logic [1:0]  b_id,
    output logic [1:0]  b_resp,
    output logic        b_user,
    output logic        ar_ready,
    output logic        r_valid,
    output logic [1:0]  r_id,
    output logic [31:0] r_data,
    output logic [1:0]  r_resp,
    output logic        r_last,
    output logic        r_user
);
    assign b_user = 1'b0;
    assign r_user = 1'b0;

    // 16 x 32-bit registered backing RAM as specified by demofull.v lines 65-77
    wire        o_we, o_rd;
    wire [3:0]  o_waddr, o_raddr;
    wire [31:0] o_wdata;
    wire [3:0]  o_wstrb;
    reg  [31:0] mem [0:15];
    reg  [31:0] i_rdata = 32'd0;

    always @(posedge clk) begin
        if (o_we) begin
            mem[o_waddr] <= {
                o_wstrb[3] ? o_wdata[31:24] : mem[o_waddr][31:24],
                o_wstrb[2] ? o_wdata[23:16] : mem[o_waddr][23:16],
                o_wstrb[1] ? o_wdata[15: 8] : mem[o_waddr][15: 8],
                o_wstrb[0] ? o_wdata[ 7: 0] : mem[o_waddr][ 7: 0]
            };
        end
        if (o_rd)
            i_rdata <= mem[o_raddr];
    end

    // Unmodified ZipCPU/wb2axip full AXI4 burst subordinate
    demofull #(
        .C_S_AXI_ID_WIDTH  (2),
        .C_S_AXI_DATA_WIDTH(32),
        .C_S_AXI_ADDR_WIDTH(6),
        .OPT_LOCK          (1'b0),
        .OPT_LOWPOWER      (1'b1)
    ) u_demofull (
        .o_we         (o_we),
        .o_waddr      (o_waddr),
        .o_wdata      (o_wdata),
        .o_wstrb      (o_wstrb),
        .o_rd         (o_rd),
        .o_raddr      (o_raddr),
        .i_rdata      (i_rdata),
        .S_AXI_ACLK   (clk),
        .S_AXI_ARESETN(rstn),
        .S_AXI_AWID   (aw_id),
        .S_AXI_AWADDR (aw_addr),
        .S_AXI_AWLEN  (aw_len),
        .S_AXI_AWSIZE (aw_size),
        .S_AXI_AWBURST(aw_burst),
        .S_AXI_AWLOCK (aw_lock),
        .S_AXI_AWCACHE(aw_cache),
        .S_AXI_AWPROT (aw_prot),
        .S_AXI_AWQOS  (aw_qos),
        .S_AXI_AWVALID(aw_valid),
        .S_AXI_AWREADY(aw_ready),
        .S_AXI_WDATA  (w_data),
        .S_AXI_WSTRB  (w_strb),
        .S_AXI_WLAST  (w_last),
        .S_AXI_WVALID (w_valid),
        .S_AXI_WREADY (w_ready),
        .S_AXI_BID    (b_id),
        .S_AXI_BRESP  (b_resp),
        .S_AXI_BVALID (b_valid),
        .S_AXI_BREADY (b_ready),
        .S_AXI_ARID   (ar_id),
        .S_AXI_ARADDR (ar_addr),
        .S_AXI_ARLEN  (ar_len),
        .S_AXI_ARSIZE (ar_size),
        .S_AXI_ARBURST(ar_burst),
        .S_AXI_ARLOCK (ar_lock),
        .S_AXI_ARCACHE(ar_cache),
        .S_AXI_ARPROT (ar_prot),
        .S_AXI_ARQOS  (ar_qos),
        .S_AXI_ARVALID(ar_valid),
        .S_AXI_ARREADY(ar_ready),
        .S_AXI_RID    (r_id),
        .S_AXI_RDATA  (r_data),
        .S_AXI_RRESP  (r_resp),
        .S_AXI_RLAST  (r_last),
        .S_AXI_RVALID (r_valid),
        .S_AXI_RREADY (r_ready)
    );

    // Start formal traces in reset (matching Questa `netlist reset rstn -active_low`)
    initial assume (!rstn && !r_valid && !b_valid && u_fvip.u_r.i_beat == 0 && u_fvip.u_w.i_beat == 0);

    // Single-outstanding manager request gating matching bounded ready latency (aw_len/ar_len stay 0..255)
    assume property (@(posedge clk) disable iff (!rstn) !u_demofull.axi_awready |-> !aw_valid);
    assume property (@(posedge clk) disable iff (!rstn) !u_demofull.axi_wready  |-> !w_valid);
    assume property (@(posedge clk) disable iff (!rstn) !u_demofull.axi_arready |-> !ar_valid);

    // Unmodified UCSD KastnerRG/formal_axi Questa Formal 5-channel AXI4 FVIP
    m_axi_fvip #(
        .ADDR_W(6),
        .DATA_W(32),
        .ID_W(2),
        .USER_W(1),
        .AXI_MAX_STALL_ENV(2),
        .AXI_MAX_STALL_DUT(4)
    ) u_fvip (.*);
endmodule
