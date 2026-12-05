// =============================================================================
// CDCForge — Parameterizable N-Stage Synchronizer with FPGA Vendor Directives
// =============================================================================
// Reference: Clifford E. Cummings, "Clock Domain Crossing (CDC) Design &
//            Verification Techniques Using SystemVerilog" (SNUG Boston 2008)
//
// Supported FPGA Targets (VENDOR parameter):
//   "XILINX"  : AMD/Xilinx 7-Series, UltraScale, UltraScale+, Versal
//               (ASYNC_REG="TRUE", SHREG_EXTRACT="NO")
//   "ACTEL"   : Microchip/Actel PolarFire, SmartFusion2, IGLOO2
//               (syn_preserve=1, syn_srlstyle="registers")
//   "RTG4"    : Microchip/Microsemi RTG4 Rad-Tolerant Flash (silicon TMR SLE)
//               (syn_preserve=1, syn_srlstyle="registers"; STAGES=3 for >125 MHz,
//               STAGES=2 for <=125 MHz with tight inter-stage SDC)
//   "RTAX"    : Microsemi/Actel RTAX-S/SL Rad-Hard Antifuse (silicon R-cell TMR)
//               (syn_preserve=1, syn_radhardlevel="none" — verify R-cell DFC1*
//               mapping in Designer report; prevents soft-TMR voter split on s0)
//   "LATTICE" : Lattice CrossLink-NX, Certus-NX, ECP5, MachXO3, iCE40
//               (syn_preserve=1, syn_srlstyle="registers")
//   "GOWIN"   : Gowin GW1N, GW2A (Tang 20K), GW5A
//               (syn_preserve=1, syn_srlstyle="registers")
//   "GENERIC" : Portable ASIC / standard RTL
//
// Stage Naming Convention:
//   Each stage uses an unambiguously named register vector (`sync_s0`, `sync_s1`,
//   and `sync_s2` for STAGES >= 3) rather than a 2D unpacked array so SDC/XDC/LDC
//   wildcards (`*sync_s0*`, `*sync_s1*`, `*sync_s2*`) NEVER collide with bit
//   indices when WIDTH > 1.
// =============================================================================
module cdcforge_sync_ff #(
    parameter int              WIDTH    = 1,
    parameter int              STAGES   = 2,
    parameter logic [WIDTH-1:0] INIT_VAL = '0,
    parameter string           VENDOR   = "GENERIC"
) (
    input  logic             dst_clk,
    input  logic             dst_rst_n,
    input  logic [WIDTH-1:0] d_async,
    output logic [WIDTH-1:0] q_sync
);

    // Clamp to at least 2 stages defensively (1-stage synchronizer is illegal)
    localparam int EFF_STAGES = (STAGES < 2) ? 2 : STAGES;

    generate
        if (VENDOR == "XILINX") begin : gen_xilinx
            (* ASYNC_REG = "TRUE", SHREG_EXTRACT = "NO" *)
            logic [WIDTH-1:0] sync_s0;
            (* ASYNC_REG = "TRUE", SHREG_EXTRACT = "NO" *)
            logic [WIDTH-1:0] sync_s1;

`ifdef FORMAL
            initial begin
                sync_s0 = INIT_VAL;
                sync_s1 = INIT_VAL;
            end
`endif

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    sync_s0 <= INIT_VAL;
                    sync_s1 <= INIT_VAL;
                end else begin
                    sync_s0 <= d_async;
                    sync_s1 <= sync_s0;
                end
            end

            if (EFF_STAGES >= 3) begin : gen_s2
                (* ASYNC_REG = "TRUE", SHREG_EXTRACT = "NO" *)
                logic [WIDTH-1:0] sync_s2;

`ifdef FORMAL
                initial sync_s2 = INIT_VAL;
`endif

                always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                    if (!dst_rst_n) sync_s2 <= INIT_VAL;
                    else            sync_s2 <= sync_s1;
                end
                assign q_sync = sync_s2;
            end else begin : gen_out
                assign q_sync = sync_s1;
            end

        end else if (VENDOR == "ACTEL") begin : gen_actel
            (* syn_preserve = 1, syn_srlstyle = "registers" *)
            logic [WIDTH-1:0] sync_s0;
            (* syn_preserve = 1, syn_srlstyle = "registers" *)
            logic [WIDTH-1:0] sync_s1;

`ifdef FORMAL
            initial begin
                sync_s0 = INIT_VAL;
                sync_s1 = INIT_VAL;
            end
`endif

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    sync_s0 <= INIT_VAL;
                    sync_s1 <= INIT_VAL;
                end else begin
                    sync_s0 <= d_async;
                    sync_s1 <= sync_s0;
                end
            end

            if (EFF_STAGES >= 3) begin : gen_s2
                (* syn_preserve = 1, syn_srlstyle = "registers" *)
                logic [WIDTH-1:0] sync_s2;

`ifdef FORMAL
                initial sync_s2 = INIT_VAL;
`endif

                always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                    if (!dst_rst_n) sync_s2 <= INIT_VAL;
                    else            sync_s2 <= sync_s1;
                end
                assign q_sync = sync_s2;
            end else begin : gen_out
                assign q_sync = sync_s1;
            end

        end else if (VENDOR == "RTG4") begin : gen_rtg4
            // Microsemi/Microchip RTG4: Rad-tolerant Flash FPGA with built-in
            // silicon TMR SLE flip-flops. STAGES=3 is strongly recommended for
            // space-flight missions, paired with microsemi_rtg4_libero.sdc.
            (* syn_preserve = 1, syn_srlstyle = "registers" *)
            logic [WIDTH-1:0] sync_s0;
            (* syn_preserve = 1, syn_srlstyle = "registers" *)
            logic [WIDTH-1:0] sync_s1;

`ifdef FORMAL
            initial begin
                sync_s0 = INIT_VAL;
                sync_s1 = INIT_VAL;
            end
`endif

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    sync_s0 <= INIT_VAL;
                    sync_s1 <= INIT_VAL;
                end else begin
                    sync_s0 <= d_async;
                    sync_s1 <= sync_s0;
                end
            end

            if (EFF_STAGES >= 3) begin : gen_s2
                (* syn_preserve = 1, syn_srlstyle = "registers" *)
                logic [WIDTH-1:0] sync_s2;

`ifdef FORMAL
                initial sync_s2 = INIT_VAL;
`endif

                always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                    if (!dst_rst_n) sync_s2 <= INIT_VAL;
                    else            sync_s2 <= sync_s1;
                end
                assign q_sync = sync_s2;
            end else begin : gen_out
                assign q_sync = sync_s1;
            end

        end else if (VENDOR == "RTAX") begin : gen_rtax
            // Microsemi/Actel RTAX-S/SL: Rad-hard antifuse FPGA with built-in
            // silicon TMR R-cells. syn_radhardlevel="none" prevents soft-TMR
            // triplication on metastability stage 0 (voter-split hazard).
            // Verify in Designer post-synthesis report that sync_s* map to
            // hardware-TMR R-cells (DFC1*), NOT unhardened C-cells.
            (* syn_preserve = 1, syn_radhardlevel = "none" *)
            logic [WIDTH-1:0] sync_s0;
            (* syn_preserve = 1, syn_radhardlevel = "none" *)
            logic [WIDTH-1:0] sync_s1;

`ifdef FORMAL
            initial begin
                sync_s0 = INIT_VAL;
                sync_s1 = INIT_VAL;
            end
`endif

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    sync_s0 <= INIT_VAL;
                    sync_s1 <= INIT_VAL;
                end else begin
                    sync_s0 <= d_async;
                    sync_s1 <= sync_s0;
                end
            end

            if (EFF_STAGES >= 3) begin : gen_s2
                (* syn_preserve = 1, syn_radhardlevel = "none" *)
                logic [WIDTH-1:0] sync_s2;

`ifdef FORMAL
                initial sync_s2 = INIT_VAL;
`endif

                always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                    if (!dst_rst_n) sync_s2 <= INIT_VAL;
                    else            sync_s2 <= sync_s1;
                end
                assign q_sync = sync_s2;
            end else begin : gen_out
                assign q_sync = sync_s1;
            end

        end else if (VENDOR == "LATTICE") begin : gen_lattice
            (* syn_preserve = 1, syn_srlstyle = "registers" *)
            logic [WIDTH-1:0] sync_s0;
            (* syn_preserve = 1, syn_srlstyle = "registers" *)
            logic [WIDTH-1:0] sync_s1;

`ifdef FORMAL
            initial begin
                sync_s0 = INIT_VAL;
                sync_s1 = INIT_VAL;
            end
`endif

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    sync_s0 <= INIT_VAL;
                    sync_s1 <= INIT_VAL;
                end else begin
                    sync_s0 <= d_async;
                    sync_s1 <= sync_s0;
                end
            end

            if (EFF_STAGES >= 3) begin : gen_s2
                (* syn_preserve = 1, syn_srlstyle = "registers" *)
                logic [WIDTH-1:0] sync_s2;

`ifdef FORMAL
                initial sync_s2 = INIT_VAL;
`endif

                always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                    if (!dst_rst_n) sync_s2 <= INIT_VAL;
                    else            sync_s2 <= sync_s1;
                end
                assign q_sync = sync_s2;
            end else begin : gen_out
                assign q_sync = sync_s1;
            end

        end else if (VENDOR == "GOWIN") begin : gen_gowin
            (* syn_preserve = 1, syn_srlstyle = "registers" *)
            logic [WIDTH-1:0] sync_s0;
            (* syn_preserve = 1, syn_srlstyle = "registers" *)
            logic [WIDTH-1:0] sync_s1;

`ifdef FORMAL
            initial begin
                sync_s0 = INIT_VAL;
                sync_s1 = INIT_VAL;
            end
`endif

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    sync_s0 <= INIT_VAL;
                    sync_s1 <= INIT_VAL;
                end else begin
                    sync_s0 <= d_async;
                    sync_s1 <= sync_s0;
                end
            end

            if (EFF_STAGES >= 3) begin : gen_s2
                (* syn_preserve = 1, syn_srlstyle = "registers" *)
                logic [WIDTH-1:0] sync_s2;

`ifdef FORMAL
                initial sync_s2 = INIT_VAL;
`endif

                always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                    if (!dst_rst_n) sync_s2 <= INIT_VAL;
                    else            sync_s2 <= sync_s1;
                end
                assign q_sync = sync_s2;
            end else begin : gen_out
                assign q_sync = sync_s1;
            end

        end else begin : gen_generic
            logic [WIDTH-1:0] sync_s0;
            logic [WIDTH-1:0] sync_s1;

`ifdef FORMAL
            initial begin
                sync_s0 = INIT_VAL;
                sync_s1 = INIT_VAL;
            end
`endif

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    sync_s0 <= INIT_VAL;
                    sync_s1 <= INIT_VAL;
                end else begin
                    sync_s0 <= d_async;
                    sync_s1 <= sync_s0;
                end
            end

            if (EFF_STAGES >= 3) begin : gen_s2
                logic [WIDTH-1:0] sync_s2;

`ifdef FORMAL
                initial sync_s2 = INIT_VAL;
`endif

                always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                    if (!dst_rst_n) sync_s2 <= INIT_VAL;
                    else            sync_s2 <= sync_s1;
                end
                assign q_sync = sync_s2;
            end else begin : gen_out
                assign q_sync = sync_s1;
            end
        end
    endgenerate

endmodule
