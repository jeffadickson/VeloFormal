// =============================================================================
// CDCForge — Multi-Stage Bit / Vector Synchronizer (Cummings SNUG 2008 §4.1)
// =============================================================================
// Parameterized N-stage (STAGES >= 2) flip-flop synchronizer with FPGA vendor
// synthesis attributes for Xilinx/AMD, Microchip/Actel, Lattice, and Gowin.
//
// Cummings Rule:
//   - Input `d_async` MUST be driven directly by a registered flip-flop in the
//     source clock domain (no combinational logic on the crossing path).
//   - For multi-bit vectors (WIDTH > 1), `d_async` MUST be Gray-encoded or
//     held stable via a closed-loop MCP handshake (see `cdcforge_gray_sync`
//     and `cdcforge_mcp_reg`).
// =============================================================================
module cdcforge_sync_ff #(
    parameter int    WIDTH    = 1,
    parameter int    STAGES   = 2,
    parameter logic [WIDTH-1:0] INIT_VAL = '0,
    // Supported targets: "GENERIC", "XILINX", "ACTEL", "LATTICE", "GOWIN"
    parameter string VENDOR   = "GENERIC"
) (
    input  logic             dst_clk,
    input  logic             dst_rst_n,
    input  logic [WIDTH-1:0] d_async,
    output logic [WIDTH-1:0] q_sync
);
    // Vendor-specific synchronizer chains with identical cycle-accurate RTL
    // semantics (proved equivalent across all 5 VENDOR targets via VeloFormal SLEC).
    generate
        if (VENDOR == "XILINX") begin : gen_xilinx
            // AMD/Xilinx UG901 / UG903 / UG912:
            //   ASYNC_REG="TRUE" packs stages into the same CLB/SLICE for max MTBF,
            //   disables SRL inference, and acts as DONT_TOUCH during synthesis.
            (* ASYNC_REG = "TRUE", SHREG_EXTRACT = "NO", DONT_TOUCH = "TRUE" *)
            logic [WIDTH-1:0] sync_pipe [0:STAGES-1];

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    for (int i = 0; i < STAGES; i++) begin
                        sync_pipe[i] <= INIT_VAL;
                    end
                end else begin
                    sync_pipe[0] <= d_async;
                    for (int i = 1; i < STAGES; i++) begin
                        sync_pipe[i] <= sync_pipe[i-1];
                    end
                end
            end
            assign q_sync = sync_pipe[STAGES-1];

        end else if (VENDOR == "ACTEL") begin : gen_actel
            // Microchip / Actel / Microsemi (PolarFire, SmartFusion2, IGLOO2, RTG4):
            //   Synplify Pro / Libero attributes prevent register merging, retiming,
            //   and shift-register inference across the metastability chain.
            (* syn_preserve = 1, syn_keep = 1, syn_srlstyle = "registers" *)
            logic [WIDTH-1:0] sync_pipe [0:STAGES-1];

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    for (int i = 0; i < STAGES; i++) begin
                        sync_pipe[i] <= INIT_VAL;
                    end
                end else begin
                    sync_pipe[0] <= d_async;
                    for (int i = 1; i < STAGES; i++) begin
                        sync_pipe[i] <= sync_pipe[i-1];
                    end
                end
            end
            assign q_sync = sync_pipe[STAGES-1];

        end else if (VENDOR == "LATTICE") begin : gen_lattice
            // Lattice Radiant / Diamond (CrossLink-NX, ECP5, MachXO3, iCE40):
            //   syn_preserve + syn_keep + NOMERGE prevent LSE / Synplify merging.
            (* syn_preserve = 1, syn_keep = 1, NOMERGE = "TRUE" *)
            logic [WIDTH-1:0] sync_pipe [0:STAGES-1];

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    for (int i = 0; i < STAGES; i++) begin
                        sync_pipe[i] <= INIT_VAL;
                    end
                end else begin
                    sync_pipe[0] <= d_async;
                    for (int i = 1; i < STAGES; i++) begin
                        sync_pipe[i] <= sync_pipe[i-1];
                    end
                end
            end
            assign q_sync = sync_pipe[STAGES-1];

        end else if (VENDOR == "GOWIN") begin : gen_gowin
            // Gowin EDA / GowinSynthesis (GW1N, GW2A, GW5A — SUG100 / UG286):
            //   syn_preserve prevents sequential optimization; syn_keep retains nets.
            (* syn_preserve = 1, syn_keep = 1 *)
            logic [WIDTH-1:0] sync_pipe [0:STAGES-1];

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    for (int i = 0; i < STAGES; i++) begin
                        sync_pipe[i] <= INIT_VAL;
                    end
                end else begin
                    sync_pipe[0] <= d_async;
                    for (int i = 1; i < STAGES; i++) begin
                        sync_pipe[i] <= sync_pipe[i-1];
                    end
                end
            end
            assign q_sync = sync_pipe[STAGES-1];

        end else begin : gen_generic
            logic [WIDTH-1:0] sync_pipe [0:STAGES-1];

            always_ff @(posedge dst_clk or negedge dst_rst_n) begin
                if (!dst_rst_n) begin
                    for (int i = 0; i < STAGES; i++) begin
                        sync_pipe[i] <= INIT_VAL;
                    end
                end else begin
                    sync_pipe[0] <= d_async;
                    for (int i = 1; i < STAGES; i++) begin
                        sync_pipe[i] <= sync_pipe[i-1];
                    end
                end
            end
            assign q_sync = sync_pipe[STAGES-1];
        end
    endgenerate
endmodule
