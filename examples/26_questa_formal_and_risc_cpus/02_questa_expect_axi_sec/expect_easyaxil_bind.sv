// IEEE 1800 SVA `bind` harness pairing two UNMODIFIED third-party open-source repositories:
//   - DUT: ZipCPU/wb2axip `easyaxil.v` (Apache 2.0, `-G OPT_LOWPOWER=1`)
//   - Security SVA: ICCAD '24 `axi-security/eXpect` AXI4-Lite security properties
//     (P_3_R, P_3_B, P_7, P_8_R, P_9_R, P_9_B, P_10_B, P_10_R, P_14, P_16 — Read Data
//     Invalidation, Reset Sanitization, Response/Data Stability, and EXOKAY prohibition).
module expect_easyaxil_sva (
    input logic        S_AXI_ACLK,
    input logic        S_AXI_ARESETN,
    input logic [3:0]  S_AXI_AWADDR,
    input logic [2:0]  S_AXI_AWPROT,
    input logic        S_AXI_AWVALID,
    input logic        S_AXI_AWREADY,
    input logic [31:0] S_AXI_WDATA,
    input logic [3:0]  S_AXI_WSTRB,
    input logic        S_AXI_WVALID,
    input logic        S_AXI_WREADY,
    input logic [1:0]  S_AXI_BRESP,
    input logic        S_AXI_BVALID,
    input logic        S_AXI_BREADY,
    input logic [3:0]  S_AXI_ARADDR,
    input logic [2:0]  S_AXI_ARPROT,
    input logic        S_AXI_ARVALID,
    input logic        S_AXI_ARREADY,
    input logic [31:0] S_AXI_RDATA,
    input logic [1:0]  S_AXI_RRESP,
    input logic        S_AXI_RVALID,
    input logic        S_AXI_RREADY
);
    initial assume (!S_AXI_ARESETN);

    // Manager-side protocol assumptions (P_3_AR/AW/W, P_4, P_5, P_6, P_8_W)
    A_M_RST: assume property (@(posedge S_AXI_ACLK) (!S_AXI_ARESETN) |=> (!S_AXI_ARVALID && !S_AXI_AWVALID && !S_AXI_WVALID));
    A_M_AR:  assume property (@(posedge S_AXI_ACLK) (S_AXI_ARESETN && S_AXI_ARVALID && !S_AXI_ARREADY) |=> (S_AXI_ARVALID && $stable(S_AXI_ARADDR) && $stable(S_AXI_ARPROT)));
    A_M_AW:  assume property (@(posedge S_AXI_ACLK) (S_AXI_ARESETN && S_AXI_AWVALID && !S_AXI_AWREADY) |=> (S_AXI_AWVALID && $stable(S_AXI_AWADDR) && $stable(S_AXI_AWPROT)));
    A_M_W:   assume property (@(posedge S_AXI_ACLK) (S_AXI_ARESETN && S_AXI_WVALID  && !S_AXI_WREADY)  |=> (S_AXI_WVALID  && $stable(S_AXI_WDATA)  && $stable(S_AXI_WSTRB)));

    // eXpect P_3_R & P_3_B: Subordinate Valid Stability under Backpressure
    P_3_R: assert property (@(posedge S_AXI_ACLK) disable iff (!S_AXI_ARESETN) (S_AXI_RVALID && !S_AXI_RREADY) |=> S_AXI_RVALID);
    P_3_B: assert property (@(posedge S_AXI_ACLK) disable iff (!S_AXI_ARESETN) (S_AXI_BVALID && !S_AXI_BREADY) |=> S_AXI_BVALID);

    // eXpect P_7: Reset Mechanism (Subordinate-driven Handshake Signals)
    P_7_1: assert property (@(posedge S_AXI_ACLK) $rose(S_AXI_ARESETN) |-> (!S_AXI_RVALID && !S_AXI_BVALID));
    P_7_2: assert property (@(posedge S_AXI_ACLK) (!S_AXI_ARESETN) |=> (!S_AXI_RVALID && !S_AXI_BVALID));

    // eXpect P_8_R, P_9_R, P_9_B: Sensitive Data & Response Stability under Backpressure
    P_8_R: assert property (@(posedge S_AXI_ACLK) disable iff (!S_AXI_ARESETN) (S_AXI_RVALID && !S_AXI_RREADY) |=> $stable(S_AXI_RDATA));
    P_9_R: assert property (@(posedge S_AXI_ACLK) disable iff (!S_AXI_ARESETN) (S_AXI_RVALID && !S_AXI_RREADY) |=> $stable(S_AXI_RRESP));
    P_9_B: assert property (@(posedge S_AXI_ACLK) disable iff (!S_AXI_ARESETN) (S_AXI_BVALID && !S_AXI_BREADY) |=> $stable(S_AXI_BRESP));

    // eXpect P_10_B & P_10_R: AXI4-Lite Error Handling (EXOKAY 2'b01 prohibited)
    P_10_B: assert property (@(posedge S_AXI_ACLK) (S_AXI_ARESETN && S_AXI_BVALID) |-> (S_AXI_BRESP != 2'b01));
    P_10_R: assert property (@(posedge S_AXI_ACLK) (S_AXI_ARESETN && S_AXI_RVALID) |-> (S_AXI_RRESP != 2'b01));

    // eXpect P_14: Reset Sanitization (RDATA, RRESP, BRESP cleared)
    P_14_1: assert property (@(posedge S_AXI_ACLK) $rose(S_AXI_ARESETN) |-> (S_AXI_RDATA == 32'd0 && S_AXI_RRESP == 2'b00 && S_AXI_BRESP == 2'b00));
    P_14_2: assert property (@(posedge S_AXI_ACLK) (!S_AXI_ARESETN) |=> (S_AXI_RDATA == 32'd0 && S_AXI_RRESP == 2'b00 && S_AXI_BRESP == 2'b00));

    // eXpect P_16: Read Data Invalidation (zero bus whenever !RVALID to prevent stale secret leaks)
    P_16: assert property (@(posedge S_AXI_ACLK) disable iff (!S_AXI_ARESETN) (!S_AXI_RVALID) |-> (S_AXI_RDATA == 32'd0));

    // Witnesses: write then non-zero readback through easyaxil's 4 register banks
    C_WR: cover property (@(posedge S_AXI_ACLK) S_AXI_ARESETN && S_AXI_BVALID && S_AXI_BREADY);
    C_RD: cover property (@(posedge S_AXI_ACLK) S_AXI_ARESETN && S_AXI_RVALID && S_AXI_RREADY && S_AXI_RDATA != 32'd0);
endmodule

bind easyaxil expect_easyaxil_sva u_expect_easyaxil_bind (.*);
