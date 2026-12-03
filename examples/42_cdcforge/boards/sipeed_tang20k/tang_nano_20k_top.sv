// =============================================================================
// CDCForge — Sipeed Tang Nano 20K / Tang Primer 20K Hardware Top-Level
// =============================================================================
// Target FPGA: Gowin GW2AR-LV18QN88C8/I7 (Tang Nano 20K) or GW2A-LV18PG256C8/I7
// (Tang Primer 20K).
//
// Clock Domains (generated from 27 MHz onboard crystal via 2 hardware rPLLs):
//   - clk_a = 27.000 MHz (crystal direct)
//   - clk_b = 37.125 MHz (rPLL #1: 27 * 11 / 8 — coprime 11:8 ratio!)
//   - clk_c = 59.400 MHz (rPLL #2: 27 * 11 / 5 — coprime 11:5 ratio!)
//
// Onboard Active-Low LEDs (`led[5:0]`, 0 = ON):
//   - led[0]: 27 MHz heartbeat (~1.6 Hz)
//   - led[1]: Both Gowin rPLLs locked
//   - led[2]: pass_count[20] (toggles every ~1M verified multi-clock round-trips)
//   - led[3]: pass_count[22] (toggles every ~4M verified multi-clock round-trips)
//   - led[4]: pass_count[24] (toggles every ~16M verified multi-clock round-trips)
//   - led[5]: ERROR indicator (OFF = 0 errors; SOLID ON = mismatch latched!)
// =============================================================================
module tang_nano_20k_top (
    input  logic       sys_clk,   // 27 MHz oscillator (Pin 4 on Nano 20K, H11 on Primer 20K)
    input  logic       btn_rst,   // User button S1 (active-high reset on Tang Nano 20K)
    output logic [5:0] led        // Active-low onboard LEDs
);
    logic clk_b, clk_c;
    logic pll1_lock, pll2_lock;
    logic arst_n;

    // rPLL #1: 27 MHz * 11 / 8 = 37.125 MHz (VCO = 37.125 * 16 = 594 MHz)
    rPLL #(
        .DEVICE          ("GW2AR-18"),
        .FCLKIN          ("27"),
        .IDIV_SEL        (7),      // /8  -> PFD = 3.375 MHz
        .FBDIV_SEL       (10),     // *11 -> CLKOUT = 37.125 MHz
        .ODIV_SEL        (16),     // VCO = 594 MHz (within 400..1200 MHz)
        .DYN_ODIV_SEL    ("false"),
        .DYN_FBDIV_SEL   ("false"),
        .DYN_IDIV_SEL    ("false"),
        .CLKFB_SEL       ("internal"),
        .CLKOUT_BYPASS   ("false"),
        .CLKOUTP_BYPASS  ("false"),
        .CLKOUTD_BYPASS  ("false"),
        .CLKOUTD_SRC     ("CLKOUT"),
        .CLKOUTD3_SRC    ("CLKOUT")
    ) u_pll_b (
        .CLKIN    (sys_clk),
        .CLKFB    (1'b0),
        .RESET    (btn_rst),
        .RESET_P  (1'b0),
        .FBDSEL   (6'b0),
        .IDSEL    (6'b0),
        .ODSEL    (6'b0),
        .PSDA     (4'b0),
        .DUTYDA   (4'b0),
        .FDLY     (4'b0),
        .CLKOUT   (clk_b),
        .LOCK     (pll1_lock),
        .CLKOUTP  (),
        .CLKOUTD  (),
        .CLKOUTD3 ()
    );

    // rPLL #2: 27 MHz * 11 / 5 = 59.400 MHz (VCO = 59.4 * 8 = 475.2 MHz)
    rPLL #(
        .DEVICE          ("GW2AR-18"),
        .FCLKIN          ("27"),
        .IDIV_SEL        (4),      // /5  -> PFD = 5.400 MHz
        .FBDIV_SEL       (10),     // *11 -> CLKOUT = 59.400 MHz
        .ODIV_SEL        (8),      // VCO = 475.2 MHz (within 400..1200 MHz)
        .DYN_ODIV_SEL    ("false"),
        .DYN_FBDIV_SEL   ("false"),
        .DYN_IDIV_SEL    ("false"),
        .CLKFB_SEL       ("internal"),
        .CLKOUT_BYPASS   ("false"),
        .CLKOUTP_BYPASS  ("false"),
        .CLKOUTD_BYPASS  ("false"),
        .CLKOUTD_SRC     ("CLKOUT"),
        .CLKOUTD3_SRC    ("CLKOUT")
    ) u_pll_c (
        .CLKIN    (sys_clk),
        .CLKFB    (1'b0),
        .RESET    (btn_rst),
        .RESET_P  (1'b0),
        .FBDSEL   (6'b0),
        .IDSEL    (6'b0),
        .ODSEL    (6'b0),
        .PSDA     (4'b0),
        .DUTYDA   (4'b0),
        .FDLY     (4'b0),
        .CLKOUT   (clk_c),
        .LOCK     (pll2_lock),
        .CLKOUTP  (),
        .CLKOUTD  (),
        .CLKOUTD3 ()
    );

    assign arst_n = ~btn_rst && pll1_lock && pll2_lock;

    logic [47:0] pass_count;
    logic [15:0] error_count;
    logic        error_sticky;
    logic [7:0]  gray_frame_c;
    logic        pulse_seen_c;

    cdcforge_tang20k_selftest_core #(
        .STAGES (2),
        .VENDOR ("GOWIN")
    ) u_selftest (
        .arst_n       (arst_n),
        .clk_a        (sys_clk),
        .clk_b        (clk_b),
        .clk_c        (clk_c),
        .run_en       (1'b1),
        .pass_count   (pass_count),
        .error_count  (error_count),
        .error_sticky (error_sticky),
        .gray_frame_c (gray_frame_c),
        .pulse_seen_c (pulse_seen_c)
    );

    // 27 MHz heartbeat counter
    logic [23:0] hb_cnt;
    always_ff @(posedge sys_clk) begin
        hb_cnt <= hb_cnt + 24'd1;
    end

    // Active-low LEDs (0 = ON)
    assign led[0] = ~hb_cnt[23];
    assign led[1] = ~(pll1_lock && pll2_lock);
    assign led[2] = ~pass_count[20];
    assign led[3] = ~pass_count[22];
    assign led[4] = ~pass_count[24];
    assign led[5] = ~error_sticky; // OFF when error-free, ON if any mismatch ever occurs
endmodule
