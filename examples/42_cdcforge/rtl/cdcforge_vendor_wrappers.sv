// =============================================================================
// CDCForge — FPGA Vendor-Specific Synchronizer Wrappers (SLEC Verified)
// =============================================================================
// Drop-in wrappers for AMD/Xilinx, Microchip/Actel, Microsemi RTG4,
// Microsemi RTAX, Lattice, and Gowin FPGAs.
// All 6 vendor variants are formally proved bit-exact sequentially equivalent
// (SLEC) to the portable GENERIC reference at both STAGES=2 and STAGES=3!
// =============================================================================

module cdcforge_sync_generic #(
    parameter int WIDTH  = 4,
    parameter int STAGES = 2
) (
    input  logic             dst_clk,
    input  logic             dst_rst_n,
    input  logic [WIDTH-1:0] d_async,
    output logic [WIDTH-1:0] q_sync
);
    cdcforge_sync_ff #(.WIDTH(WIDTH), .STAGES(STAGES), .VENDOR("GENERIC")) u_sync (.*);
endmodule

module cdcforge_sync_generic_3s #(
    parameter int WIDTH  = 4,
    parameter int STAGES = 3
) (
    input  logic             dst_clk,
    input  logic             dst_rst_n,
    input  logic [WIDTH-1:0] d_async,
    output logic [WIDTH-1:0] q_sync
);
    cdcforge_sync_ff #(.WIDTH(WIDTH), .STAGES(STAGES), .VENDOR("GENERIC")) u_sync (.*);
endmodule

module cdcforge_sync_xilinx #(
    parameter int WIDTH  = 4,
    parameter int STAGES = 2
) (
    input  logic             dst_clk,
    input  logic             dst_rst_n,
    input  logic [WIDTH-1:0] d_async,
    output logic [WIDTH-1:0] q_sync
);
    cdcforge_sync_ff #(.WIDTH(WIDTH), .STAGES(STAGES), .VENDOR("XILINX")) u_sync (.*);
endmodule

module cdcforge_sync_actel #(
    parameter int WIDTH  = 4,
    parameter int STAGES = 2
) (
    input  logic             dst_clk,
    input  logic             dst_rst_n,
    input  logic [WIDTH-1:0] d_async,
    output logic [WIDTH-1:0] q_sync
);
    cdcforge_sync_ff #(.WIDTH(WIDTH), .STAGES(STAGES), .VENDOR("ACTEL")) u_sync (.*);
endmodule

module cdcforge_sync_lattice #(
    parameter int WIDTH  = 4,
    parameter int STAGES = 2
) (
    input  logic             dst_clk,
    input  logic             dst_rst_n,
    input  logic [WIDTH-1:0] d_async,
    output logic [WIDTH-1:0] q_sync
);
    cdcforge_sync_ff #(.WIDTH(WIDTH), .STAGES(STAGES), .VENDOR("LATTICE")) u_sync (.*);
endmodule

module cdcforge_sync_gowin #(
    parameter int WIDTH  = 4,
    parameter int STAGES = 2
) (
    input  logic             dst_clk,
    input  logic             dst_rst_n,
    input  logic [WIDTH-1:0] d_async,
    output logic [WIDTH-1:0] q_sync
);
    cdcforge_sync_ff #(.WIDTH(WIDTH), .STAGES(STAGES), .VENDOR("GOWIN")) u_sync (.*);
endmodule

module cdcforge_sync_rtg4 #(
    parameter int WIDTH  = 4,
    parameter int STAGES = 3
) (
    input  logic             dst_clk,
    input  logic             dst_rst_n,
    input  logic [WIDTH-1:0] d_async,
    output logic [WIDTH-1:0] q_sync
);
    cdcforge_sync_ff #(.WIDTH(WIDTH), .STAGES(STAGES), .VENDOR("RTG4")) u_sync (.*);
endmodule

module cdcforge_sync_rtax #(
    parameter int WIDTH  = 4,
    parameter int STAGES = 3
) (
    input  logic             dst_clk,
    input  logic             dst_rst_n,
    input  logic [WIDTH-1:0] d_async,
    output logic [WIDTH-1:0] q_sync
);
    cdcforge_sync_ff #(.WIDTH(WIDTH), .STAGES(STAGES), .VENDOR("RTAX")) u_sync (.*);
endmodule
