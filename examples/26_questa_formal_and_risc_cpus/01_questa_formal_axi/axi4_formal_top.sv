// Formal verification harness binding KastnerRG/formal_axi's Questa Formal AXI4 FVIP
// (`m_axi_fvip` across all 5 channels: AW, AR, W, R, B) to `axi4_sub_dut`.
`define MASTER
`include "axi_fvip.sv"
`undef MASTER

module axi4_formal_top (
    input  logic        clk,
    input  logic        rstn,
    input  logic        aw_valid,
    input  logic [3:0]  aw_id,
    input  logic [31:0] aw_addr,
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
    input  logic [3:0]  ar_id,
    input  logic [31:0] ar_addr,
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
    output logic [3:0]  b_id,
    output logic [1:0]  b_resp,
    output logic        b_user,
    output logic        ar_ready,
    output logic        r_valid,
    output logic [3:0]  r_id,
    output logic [31:0] r_data,
    output logic [1:0]  r_resp,
    output logic        r_last,
    output logic        r_user
);
    axi4_sub_dut u_dut (.*);

    // Questa Formal `netlist reset rstn -active_low` starts formal traces in reset.
    initial assume (!rstn);

    // Single-outstanding write channel ordering matching subordinate ready latency
    assume property (@(posedge clk) disable iff (!rstn) u_dut.aw_seen |-> (w_valid && w_last && !aw_valid));

    // Instantiate UCSD KastnerRG/formal_axi Questa Formal AXI4 FVIP (all 5 channels)
    m_axi_fvip #(
        .ADDR_W(32),
        .DATA_W(32),
        .ID_W(4),
        .USER_W(1),
        .AXI_MAX_STALL_ENV(2),
        .AXI_MAX_STALL_DUT(4)
    ) u_fvip (.*);
endmodule
