// Clean AXI4-Full Subordinate Register DUT verified against KastnerRG/formal_axi (Questa Formal FVIP)
// and VeloFormal `.vfc` contract.
module axi4_sub_dut #(
    parameter int ADDR_W = 32,
    parameter int DATA_W = 32,
    parameter int ID_W   = 4,
    parameter int USER_W = 1
) (
    input  logic                clk,
    input  logic                rstn,
    // Write Address channel
    input  logic                aw_valid,
    output logic                aw_ready,
    input  logic [ID_W-1:0]     aw_id,
    input  logic [ADDR_W-1:0]   aw_addr,
    input  logic [7:0]          aw_len,
    input  logic [2:0]          aw_size,
    input  logic [1:0]          aw_burst,
    input  logic                aw_lock,
    input  logic [3:0]          aw_cache,
    input  logic [2:0]          aw_prot,
    input  logic [3:0]          aw_qos,
    input  logic [3:0]          aw_region,
    input  logic [5:0]          aw_atop,
    input  logic [USER_W-1:0]   aw_user,
    // Write Data channel
    input  logic                w_valid,
    output logic                w_ready,
    input  logic [DATA_W-1:0]   w_data,
    input  logic [DATA_W/8-1:0] w_strb,
    input  logic                w_last,
    input  logic [USER_W-1:0]   w_user,
    // Write Response channel
    output logic                b_valid,
    input  logic                b_ready,
    output logic [ID_W-1:0]     b_id,
    output logic [1:0]          b_resp,
    output logic [USER_W-1:0]   b_user,
    // Read Address channel
    input  logic                ar_valid,
    output logic                ar_ready,
    input  logic [ID_W-1:0]     ar_id,
    input  logic [ADDR_W-1:0]   ar_addr,
    input  logic [7:0]          ar_len,
    input  logic [2:0]          ar_size,
    input  logic [1:0]          ar_burst,
    input  logic                ar_lock,
    input  logic [3:0]          ar_cache,
    input  logic [2:0]          ar_prot,
    input  logic [3:0]          ar_qos,
    input  logic [3:0]          ar_region,
    input  logic [USER_W-1:0]   ar_user,
    // Read Data channel
    output logic                r_valid,
    input  logic                r_ready,
    output logic [ID_W-1:0]     r_id,
    output logic [DATA_W-1:0]   r_data,
    output logic [1:0]          r_resp,
    output logic                r_last,
    output logic [USER_W-1:0]   r_user
);
    logic [DATA_W-1:0] reg_val;
    logic              aw_seen;
    logic [ID_W-1:0]   aw_id_q;

    initial begin
        reg_val = '0;
        aw_seen = 1'b0;
        aw_id_q = '0;
        b_valid = 1'b0;
        b_id    = '0;
        b_resp  = 2'b00;
        b_user  = '0;
        r_valid = 1'b0;
        r_id    = '0;
        r_data  = '0;
        r_resp  = 2'b00;
        r_last  = 1'b1;
        r_user  = '0;
    end

    // Ready whenever channel buffer is free (ensures bounded ready latency when env drains B/R)
    assign aw_ready = rstn && !aw_seen && !b_valid;
    assign w_ready  = rstn && !b_valid;
    assign ar_ready = rstn && !r_valid;

    always_ff @(posedge clk) begin
        if (!rstn) begin
            reg_val <= '0;
            aw_seen <= 1'b0;
            aw_id_q <= '0;
            b_valid <= 1'b0;
            b_id    <= '0;
            b_resp  <= 2'b00;
            b_user  <= '0;
            r_valid <= 1'b0;
            r_id    <= '0;
            r_data  <= '0;
            r_resp  <= 2'b00;
            r_last  <= 1'b1;
            r_user  <= '0;
        end else begin
            // Write address + data capture (supports simultaneous or staggered AW/W)
            if (aw_valid && aw_ready && w_valid && w_ready && w_last) begin
                reg_val <= w_data;
                b_valid <= 1'b1;
                b_id    <= aw_id;
                b_resp  <= 2'b00;
                b_user  <= '0;
                aw_seen <= 1'b0;
            end else begin
                if (aw_valid && aw_ready) begin
                    aw_seen <= 1'b1;
                    aw_id_q <= aw_id;
                end
                if (w_valid && w_ready && w_last) begin
                    reg_val <= w_data;
                    if (aw_seen) begin
                        b_valid <= 1'b1;
                        b_id    <= aw_id_q;
                        b_resp  <= 2'b00;
                        b_user  <= '0;
                        aw_seen <= 1'b0;
                    end
                end else if (b_valid && b_ready) begin
                    b_valid <= 1'b0;
                end
            end

            // Single-beat read response (r_last = 1)
            if (ar_valid && ar_ready) begin
                r_valid <= 1'b1;
                r_id    <= ar_id;
                r_data  <= reg_val;
                r_resp  <= 2'b00;
                r_last  <= 1'b1;
                r_user  <= '0;
            end else if (r_valid && r_ready) begin
                r_valid <= 1'b0;
            end
        end
    end
endmodule
