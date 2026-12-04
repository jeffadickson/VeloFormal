// =============================================================================
// CDCForge — Sipeed Tang Nano 20K / Tang Primer 20K Hardware Top-Level
// =============================================================================
// Board Targets:
//   - Tang Nano 20K  : PLL_DEVICE="GW2AR-18"  (or "GW2AR-18C"), BTN_RST_ACTIVE_HIGH=1'b1
//   - Tang Primer 20K: PLL_DEVICE="GW2A-18C",                   BTN_RST_ACTIVE_HIGH=1'b0
//
// Clocks generated from the 27.000 MHz board crystal:
//   - clk_a : 27.000 MHz (crystal direct)
//   - clk_b : 37.125 MHz (rPLL #1: FBDIV=10, IDIV=7 -> 27 * 11 / 8, coprime)
//   - clk_c : 59.400 MHz (rPLL #2: FBDIV=10, IDIV=4 -> 27 * 11 / 5, coprime)
//
// Glitch-Free Reset Architecture:
//   - `btn_rst`, `pll1_lock`, and `pll2_lock` are synchronized into `sys_clk`
//     and qualified by a 16-bit debounce/lock-hold counter before driving a
//     single registered `arst_n` flip-flop (zero combinational reset glitches!).
//
// Onboard Active-Low LEDs (`led[5:0]`, 0 = ON):
//   led[0] : 27 MHz heartbeat (~1.6 Hz)
//   led[1] : PLLs locked + auxiliary pulse_sync / gray_sync / sync_ff alive
//   led[2] : pass_count[20] (toggles every ~1M error-free round-trips)
//   led[3] : pass_count[22] (toggles every ~4M error-free round-trips)
//   led[4] : pass_count[24] (toggles every ~16M error-free round-trips)
//   led[5] : error_sticky   (OFF = 0 errors; ON = sticky mismatch detected!)
// =============================================================================
module tang_nano_20k_top #(
    parameter string PLL_DEVICE          = "GW2AR-18",
    parameter bit    BTN_RST_ACTIVE_HIGH = 1'b1
) (
    input  logic       sys_clk,   // 27 MHz oscillator (Pin 4 Nano / Pin H11 Primer)
    input  logic       btn_rst,   // S1 button (active-high Nano / active-low Primer)
    output logic [5:0] led        // 6 active-low onboard LEDs
);
    logic rst_btn_active;
    assign rst_btn_active = BTN_RST_ACTIVE_HIGH ? btn_rst : ~btn_rst;

    // -------------------------------------------------------------------------
    // Gowin rPLL #1: 27.000 MHz -> 37.125 MHz (coprime 11:8)
    // -------------------------------------------------------------------------
    logic clk_b, pll1_lock;
    rPLL #(
        .FCLKIN("27"),
        .IDIV_SEL(7),           // divide by 8
        .FBDIV_SEL(10),         // multiply by 11
        .ODIV_SEL(16),          // VCO = 594 MHz, CLKOUT = 37.125 MHz
        .DEVICE(PLL_DEVICE)
    ) u_pll_b (
        .CLKOUT  (clk_b),
        .LOCK    (pll1_lock),
        .CLKOUTP (),
        .CLKOUTD (),
        .CLKOUTD3(),
        .RESET   (rst_btn_active),
        .RESET_P (1'b0),
        .CLKIN   (sys_clk),
        .CLKFB   (1'b0),
        .FBDSEL  (6'b0),
        .IDSEL   (6'b0),
        .ODSEL   (6'b0),
        .PSDA    (4'b0),
        .DUTYDA  (4'b0),
        .FDLY    (4'b0)
    );

    // -------------------------------------------------------------------------
    // Gowin rPLL #2: 27.000 MHz -> 59.400 MHz (coprime 11:5)
    // -------------------------------------------------------------------------
    logic clk_c, pll2_lock;
    rPLL #(
        .FCLKIN("27"),
        .IDIV_SEL(4),           // divide by 5
        .FBDIV_SEL(10),         // multiply by 11
        .ODIV_SEL(16),          // VCO = 950.4 MHz, CLKOUT = 59.400 MHz
        .DEVICE(PLL_DEVICE)
    ) u_pll_c (
        .CLKOUT  (clk_c),
        .LOCK    (pll2_lock),
        .CLKOUTP (),
        .CLKOUTD (),
        .CLKOUTD3(),
        .RESET   (rst_btn_active),
        .RESET_P (1'b0),
        .CLKIN   (sys_clk),
        .CLKFB   (1'b0),
        .FBDSEL  (6'b0),
        .IDSEL   (6'b0),
        .ODSEL   (6'b0),
        .PSDA    (4'b0),
        .DUTYDA  (4'b0),
        .FDLY    (4'b0)
    );

    // -------------------------------------------------------------------------
    // Glitch-Free Registered Reset Generator in always-running 27 MHz sys_clk
    // -------------------------------------------------------------------------
    logic rst_btn_sync, pll1_lock_sync, pll2_lock_sync;
    cdcforge_sync_ff #(.WIDTH(1), .STAGES(2), .INIT_VAL(1'b1), .VENDOR("GOWIN")) u_sync_btn (
        .dst_clk(sys_clk), .dst_rst_n(1'b1), .d_async(rst_btn_active), .q_sync(rst_btn_sync)
    );
    cdcforge_sync_ff #(.WIDTH(1), .STAGES(2), .INIT_VAL(1'b0), .VENDOR("GOWIN")) u_sync_lock1 (
        .dst_clk(sys_clk), .dst_rst_n(1'b1), .d_async(pll1_lock), .q_sync(pll1_lock_sync)
    );
    cdcforge_sync_ff #(.WIDTH(1), .STAGES(2), .INIT_VAL(1'b0), .VENDOR("GOWIN")) u_sync_lock2 (
        .dst_clk(sys_clk), .dst_rst_n(1'b1), .d_async(pll2_lock), .q_sync(pll2_lock_sync)
    );

    logic [15:0] rst_hold_cnt;
    logic        arst_n_reg;
    always_ff @(posedge sys_clk) begin
        if (rst_btn_sync || !pll1_lock_sync || !pll2_lock_sync) begin
            rst_hold_cnt <= 16'd0;
            arst_n_reg   <= 1'b0;
        end else if (rst_hold_cnt != 16'hFFFF) begin
            rst_hold_cnt <= rst_hold_cnt + 16'd1;
            arst_n_reg   <= 1'b0;
        end else begin
            arst_n_reg   <= 1'b1;
        end
    end

    // -------------------------------------------------------------------------
    // Self-Checking 8-Primitive CDC Core
    // -------------------------------------------------------------------------
    logic [47:0] pass_count;
    logic [15:0] error_count;
    logic        error_sticky;
    logic [7:0]  gray_frame_c;
    logic        pulse_seen_c;
    logic        aux_en_b;

    cdcforge_tang20k_selftest_core #(
        .STAGES (2),
        .VENDOR ("GOWIN")
    ) u_core (
        .arst_n       (arst_n_reg),
        .clk_a        (sys_clk),
        .clk_b        (clk_b),
        .clk_c        (clk_c),
        .run_en       (1'b1),
        .pass_count   (pass_count),
        .error_count  (error_count),
        .error_sticky (error_sticky),
        .gray_frame_c (gray_frame_c),
        .pulse_seen_c (pulse_seen_c),
        .aux_en_b     (aux_en_b)
    );

    // Synchronize auxiliary status back into sys_clk so GowinSynthesis cannot
    // dead-code-prune u_pulse, u_gray, or u_en_sync!
    logic pulse_seen_a, gray_lsb_a, aux_en_a;
    cdcforge_sync_ff #(.WIDTH(1), .STAGES(2), .INIT_VAL(1'b0), .VENDOR("GOWIN")) u_obs_pulse (
        .dst_clk(sys_clk), .dst_rst_n(arst_n_reg), .d_async(pulse_seen_c), .q_sync(pulse_seen_a)
    );
    // Register reduction in clk_c before crossing into sys_clk (no comb before sync,
    // and no cross-domain async reset: gray_frame_c is held 0 by rst_c_n during reset).
    logic gray_nonzero_c;
    always_ff @(posedge clk_c) begin
        gray_nonzero_c <= (|gray_frame_c);
    end

    cdcforge_sync_ff #(.WIDTH(1), .STAGES(2), .INIT_VAL(1'b0), .VENDOR("GOWIN")) u_obs_gray (
        .dst_clk(sys_clk), .dst_rst_n(arst_n_reg), .d_async(gray_nonzero_c), .q_sync(gray_lsb_a)
    );
    cdcforge_sync_ff #(.WIDTH(1), .STAGES(2), .INIT_VAL(1'b0), .VENDOR("GOWIN")) u_obs_en (
        .dst_clk(sys_clk), .dst_rst_n(arst_n_reg), .d_async(aux_en_b), .q_sync(aux_en_a)
    );

    // Heartbeat divider in 27 MHz clk_a (reset cleanly on arst_n_reg)
    logic [23:0] hb_cnt;
    always_ff @(posedge sys_clk or negedge arst_n_reg) begin
        if (!arst_n_reg) hb_cnt <= 24'd0;
        else             hb_cnt <= hb_cnt + 24'd1;
    end

    // Active-low LEDs (0 = ON, 1 = OFF)
    assign led[0] = ~hb_cnt[23];
    assign led[1] = ~(arst_n_reg && pulse_seen_a && aux_en_a && gray_lsb_a);
    assign led[2] = ~pass_count[20];
    assign led[3] = ~pass_count[22];
    assign led[4] = ~pass_count[24];
    assign led[5] = ~error_sticky;
endmodule
