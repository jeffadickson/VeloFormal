// =============================================================================
// CDCForge — Sipeed Tang 20K Self-Checking Multi-Clock CDC Stress Core
// =============================================================================
// Exercises ALL 8 CDCForge primitives continuously in a 3-clock-domain ring:
//
//   clk_a (27.000 MHz) ──► cdcforge_mcp_reg      ──► clk_b (37.125 MHz)
//   clk_b (37.125 MHz) ──► cdcforge_async_fifo   ──► clk_c (59.400 MHz)
//   clk_c (59.400 MHz) ──► cdcforge_bus_mailbox  ──► clk_b (37.125 MHz)
//   clk_b (37.125 MHz) ──► cdcforge_skid_buffer  ──► clk_a (27.000 MHz)
//
// Parallel auxiliary crossings exercised on every epoch:
//   - cdcforge_reset_sync (×3: independent synced reset per clock domain)
//   - cdcforge_sync_ff    (run_en input sync + clk_a -> clk_b status sync)
//   - cdcforge_pulse_sync (closed-loop epoch pulse clk_a -> clk_c, respecting src_busy)
//   - cdcforge_gray_sync  (monotonic frame counter clk_a -> clk_c)
//
// Flow-Control & Overflow Safety:
//   - An exact `inflight_cnt` in `clk_a` bounds total in-flight words across
//     the ring to <= 8 (matching `u_hop2_fifo` DEPTH = 8), mathematically
//     preventing FIFO overflow under ANY arbitrary clock ratio.
//   - Zero CDC reconvergence: `u_hop2_fifo.winc` is driven directly by
//     `mcp_dst_valid` (never gated by a separately synchronized enable).
// =============================================================================
module cdcforge_tang20k_selftest_core #(
    parameter int    STAGES = 2,
    parameter string VENDOR = "GOWIN"
) (
    input  logic        arst_n,
    input  logic        clk_a,   // 27.000 MHz (crystal)
    input  logic        clk_b,   // 37.125 MHz (rPLL #1, coprime 11:8)
    input  logic        clk_c,   // 59.400 MHz (rPLL #2, coprime 11:5)
    input  logic        run_en,

    output logic [47:0] pass_count,
    output logic [15:0] error_count,
    output logic        error_sticky,
    output logic [7:0]  gray_frame_c,
    output logic        pulse_seen_c,
    output logic        aux_en_b
);
    // -------------------------------------------------------------------------
    // 1. Per-Domain Async-Assert / Sync-Deassert Reset Bridges
    // -------------------------------------------------------------------------
    logic rst_a_n, rst_b_n, rst_c_n;

    cdcforge_reset_sync #(.STAGES(STAGES), .VENDOR(VENDOR)) u_rst_a (
        .dst_clk(clk_a), .arst_n(arst_n), .srst_n(rst_a_n)
    );
    cdcforge_reset_sync #(.STAGES(STAGES), .VENDOR(VENDOR)) u_rst_b (
        .dst_clk(clk_b), .arst_n(arst_n), .srst_n(rst_b_n)
    );
    cdcforge_reset_sync #(.STAGES(STAGES), .VENDOR(VENDOR)) u_rst_c (
        .dst_clk(clk_c), .arst_n(arst_n), .srst_n(rst_c_n)
    );

    // -------------------------------------------------------------------------
    // 2. Control Bit Synchronizers (`cdcforge_sync_ff`) — No Reconvergence!
    // -------------------------------------------------------------------------
    logic run_en_a, run_en_b;
    cdcforge_sync_ff #(.WIDTH(1), .STAGES(STAGES), .INIT_VAL(1'b0), .VENDOR(VENDOR)) u_en_sync_a (
        .dst_clk(clk_a), .dst_rst_n(rst_a_n), .d_async(run_en), .q_sync(run_en_a)
    );
    cdcforge_sync_ff #(.WIDTH(1), .STAGES(STAGES), .INIT_VAL(1'b0), .VENDOR(VENDOR)) u_en_sync (
        .dst_clk(clk_b), .dst_rst_n(rst_b_n), .d_async(run_en_a), .q_sync(run_en_b)
    );
    assign aux_en_b = run_en_b;

    // -------------------------------------------------------------------------
    // 3. Deterministic 16-bit LFSR Generator & Credit Counter (clk_a)
    //    Polynomial: x^16 + x^14 + x^13 + x^11 + 1 (maximal period 65,535)
    // -------------------------------------------------------------------------
    logic [15:0] tx_lfsr;
    logic [15:0] tx_lfsr_next;
    logic [3:0]  inflight_cnt;
    logic        mcp_src_ready;
    logic        tx_can_launch;
    logic        tx_fire;
    logic        rx_valid;
    logic [15:0] rx_data;

    assign tx_lfsr_next  = {tx_lfsr[14:0], tx_lfsr[15] ^ tx_lfsr[13] ^ tx_lfsr[12] ^ tx_lfsr[10]};
    assign tx_can_launch = run_en_a && (inflight_cnt < 4'd8);
    assign tx_fire       = tx_can_launch && mcp_src_ready;

    always_ff @(posedge clk_a or negedge rst_a_n) begin
        if (!rst_a_n) begin
            tx_lfsr      <= 16'hACE1;
            inflight_cnt <= 4'd0;
        end else begin
            if (tx_fire) tx_lfsr <= tx_lfsr_next;
            case ({tx_fire, rx_valid})
                2'b10:   inflight_cnt <= inflight_cnt + 4'd1;
                2'b01:   if (inflight_cnt > 4'd0) inflight_cnt <= inflight_cnt - 4'd1;
                default: inflight_cnt <= inflight_cnt;
            endcase
        end
    end

    // -------------------------------------------------------------------------
    // 4. Auxiliary Crossings: Closed-Loop Pulse Sync & Gray Counter Sync
    // -------------------------------------------------------------------------
    logic pulse_busy_a;
    logic pulse_dst_c;
    cdcforge_pulse_sync #(.STAGES(STAGES), .VENDOR(VENDOR)) u_pulse (
        .src_clk(clk_a), .src_rst_n(rst_a_n),
        .src_pulse(tx_fire && !pulse_busy_a), .src_busy(pulse_busy_a),
        .dst_clk(clk_c), .dst_rst_n(rst_c_n), .dst_pulse(pulse_dst_c)
    );
    always_ff @(posedge clk_c or negedge rst_c_n) begin
        if (!rst_c_n)         pulse_seen_c <= 1'b0;
        else if (pulse_dst_c) pulse_seen_c <= 1'b1;
    end

    logic [7:0] gray_src_bin, gray_src_g, gray_dst_g;
    cdcforge_gray_sync #(.WIDTH(8), .STAGES(STAGES), .VENDOR(VENDOR)) u_gray (
        .src_clk(clk_a), .src_rst_n(rst_a_n), .src_inc(tx_fire),
        .src_bin(gray_src_bin), .src_gray(gray_src_g),
        .dst_clk(clk_c), .dst_rst_n(rst_c_n), .dst_gray(gray_dst_g), .dst_bin(gray_frame_c)
    );

    // -------------------------------------------------------------------------
    // 5. Hop 1 (clk_a -> clk_b): Cummings MCP Register Synchronizer
    // -------------------------------------------------------------------------
    logic        mcp_dst_valid;
    logic [15:0] mcp_dst_data;
    cdcforge_mcp_reg #(.DATA_W(16), .STAGES(STAGES), .VENDOR(VENDOR)) u_hop1_mcp (
        .src_clk(clk_a), .src_rst_n(rst_a_n),
        .src_valid(tx_can_launch), .src_ready(mcp_src_ready), .src_data(tx_lfsr),
        .dst_clk(clk_b), .dst_rst_n(rst_b_n),
        .dst_valid(mcp_dst_valid), .dst_data(mcp_dst_data)
    );

    // -------------------------------------------------------------------------
    // 6. Hop 2 (clk_b -> clk_c): Cummings Dual-Clock Async FIFO (DEPTH = 8)
    // -------------------------------------------------------------------------
    logic        fifo_wfull, fifo_rempty;
    logic [15:0] fifo_rdata;
    logic        mbx_src_ready;
    logic        fifo_rinc;

    assign fifo_rinc = ~fifo_rempty && mbx_src_ready;

    cdcforge_async_fifo #(.DATA_W(16), .ADDR_W(3), .STAGES(STAGES), .VENDOR(VENDOR)) u_hop2_fifo (
        .wclk(clk_b), .wrst_n(rst_b_n),
        .winc(mcp_dst_valid), .wdata(mcp_dst_data), .wfull(fifo_wfull),
        .rclk(clk_c), .rrst_n(rst_c_n),
        .rinc(fifo_rinc), .rdata(fifo_rdata), .rempty(fifo_rempty)
    );

    // -------------------------------------------------------------------------
    // 7. Hop 3 (clk_c -> clk_b): Backpressured Ready/Valid Bus Mailbox
    // -------------------------------------------------------------------------
    logic        mbx_dst_valid;
    logic [15:0] mbx_dst_data;
    logic        skid_src_ready;

    cdcforge_bus_mailbox #(.DATA_W(16), .STAGES(STAGES), .VENDOR(VENDOR)) u_hop3_mailbox (
        .src_clk(clk_c), .src_rst_n(rst_c_n),
        .src_valid(~fifo_rempty), .src_ready(mbx_src_ready), .src_data(fifo_rdata),
        .dst_clk(clk_b), .dst_rst_n(rst_b_n),
        .dst_valid(mbx_dst_valid), .dst_ready(skid_src_ready), .dst_data(mbx_dst_data)
    );

    // -------------------------------------------------------------------------
    // 8. Hop 4 (clk_b -> clk_a): 2-Entry Ping-Pong Gray CDC Skid Buffer
    // -------------------------------------------------------------------------
    cdcforge_skid_buffer #(.DATA_W(16), .STAGES(STAGES), .VENDOR(VENDOR)) u_hop4_skid (
        .src_clk(clk_b), .src_rst_n(rst_b_n),
        .src_valid(mbx_dst_valid), .src_ready(skid_src_ready), .src_data(mbx_dst_data),
        .dst_clk(clk_a), .dst_rst_n(rst_a_n),
        .dst_valid(rx_valid), .dst_ready(1'b1), .dst_data(rx_data)
    );

    // -------------------------------------------------------------------------
    // 9. Self-Checking Scoreboard & Error-Free Iteration Counter (clk_a)
    // -------------------------------------------------------------------------
    logic [15:0] exp_lfsr;
    logic [15:0] exp_lfsr_next;
    assign exp_lfsr_next = {exp_lfsr[14:0], exp_lfsr[15] ^ exp_lfsr[13] ^ exp_lfsr[12] ^ exp_lfsr[10]};

`ifdef FORMAL
    initial begin
        tx_lfsr      = 16'hACE1;
        exp_lfsr     = 16'hACE1;
        inflight_cnt = 4'd0;
        pass_count   = 48'd0;
        error_count  = 16'd0;
        error_sticky = 1'b0;
        pulse_seen_c = 1'b0;
    end
`endif

    always_ff @(posedge clk_a or negedge rst_a_n) begin
        if (!rst_a_n) begin
            exp_lfsr     <= 16'hACE1;
            pass_count   <= 48'd0;
            error_count  <= 16'd0;
            error_sticky <= 1'b0;
        end else if (rx_valid) begin
            exp_lfsr <= exp_lfsr_next;
            if (rx_data == exp_lfsr) begin
                pass_count <= pass_count + 48'd1;
            end else begin
                error_sticky <= 1'b1;
                error_count  <= error_count + 16'd1;
            end
        end
    end
endmodule
