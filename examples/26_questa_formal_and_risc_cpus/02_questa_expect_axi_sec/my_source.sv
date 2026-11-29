// Clean AXI4-Lite Security-Hardened Subordinate (`my_source`)
// Satisfies the ICCAD '24 `axi-security/eXpect` Questa Formal AXI4-Lite security properties,
// including channel ordering (P_1, P_2), backpressure stability (P_3..P_9), AXI4-Lite EXOKAY
// prohibition (P_10), reset sanitization (P_7, P_14), and RDATA zero-invalidation when !RVALID (P_16).
module my_source (
    input  logic        S_AXI_ACLK,
    input  logic        S_AXI_ARESETN,
    input  logic [3:0]  S_AXI_AWADDR,
    input  logic [2:0]  S_AXI_AWPROT,
    input  logic        S_AXI_AWVALID,
    output logic        S_AXI_AWREADY,
    input  logic [31:0] S_AXI_WDATA,
    input  logic [3:0]  S_AXI_WSTRB,
    input  logic        S_AXI_WVALID,
    output logic        S_AXI_WREADY,
    output logic [1:0]  S_AXI_BRESP,
    output logic        S_AXI_BVALID,
    input  logic        S_AXI_BREADY,
    input  logic [3:0]  S_AXI_ARADDR,
    input  logic [2:0]  S_AXI_ARPROT,
    input  logic        S_AXI_ARVALID,
    output logic        S_AXI_ARREADY,
    output logic [31:0] S_AXI_RDATA,
    output logic [1:0]  S_AXI_RRESP,
    output logic        S_AXI_RVALID,
    input  logic        S_AXI_RREADY
);
    logic [31:0] reg_val;

    initial begin
        reg_val      = 32'd0;
        S_AXI_BVALID = 1'b0;
        S_AXI_BRESP  = 2'b00;
        S_AXI_RVALID = 1'b0;
        S_AXI_RDATA  = 32'd0;
        S_AXI_RRESP  = 2'b00;
    end

    // Channel ordering (P_1, P_2): accept AR only when !RVALID; accept AW+W only when !BVALID
    wire do_wr = S_AXI_ARESETN && S_AXI_AWVALID && S_AXI_WVALID && !S_AXI_BVALID;
    wire do_rd = S_AXI_ARESETN && S_AXI_ARVALID && !S_AXI_RVALID;

    assign S_AXI_AWREADY = do_wr;
    assign S_AXI_WREADY  = do_wr;
    assign S_AXI_ARREADY = do_rd;

    always_ff @(posedge S_AXI_ACLK) begin
        if (!S_AXI_ARESETN) begin
            reg_val      <= 32'd0;
            S_AXI_BVALID <= 1'b0;
            S_AXI_BRESP  <= 2'b00;
            S_AXI_RVALID <= 1'b0;
            S_AXI_RDATA  <= 32'd0;
            S_AXI_RRESP  <= 2'b00;
        end else begin
            // Write channel
            if (do_wr) begin
                reg_val      <= S_AXI_WDATA;
                S_AXI_BVALID <= 1'b1;
                S_AXI_BRESP  <= (S_AXI_AWADDR[3:2] == 2'b00) ? 2'b00 : 2'b10; // OKAY or SLVERR (never EXOKAY)
            end else if (S_AXI_BVALID && S_AXI_BREADY) begin
                S_AXI_BVALID <= 1'b0;
                S_AXI_BRESP  <= 2'b00;
            end

            // Read channel with eXpect P_16 zero-invalidation when !RVALID
            if (do_rd) begin
                S_AXI_RVALID <= 1'b1;
                S_AXI_RDATA  <= (S_AXI_ARADDR[3:2] == 2'b00) ? reg_val : 32'd0;
                S_AXI_RRESP  <= (S_AXI_ARADDR[3:2] == 2'b00) ? 2'b00 : 2'b10; // OKAY or SLVERR
            end else if (S_AXI_RVALID && S_AXI_RREADY) begin
                S_AXI_RVALID <= 1'b0;
                S_AXI_RDATA  <= 32'd0; // Security: clear bus on handshake completion (P_16)
                S_AXI_RRESP  <= 2'b00;
            end
        end
    end
endmodule
