# VeloFormal Examples

Forty-two self-contained, verified formal verification examples covering every SymbiYosys-class engine, Questa One / Questa Formal App (including ISO 26262 Fault Analysis, UPF PowerCheck, SLEC LPGC, APB Register Check, PropCheck Dead-End & AutoCheck FSM Livelock/Unreachable), `.vfc` v1.0/v1.1 Contract DSL & Cameo.Formal vs traditional SVA, ZipCPU's formal verification corpus, real-world Questa Formal AXI suites & formally verified RISC / RISC-V CPUs (NERV, OpenTitan Ibex, SERV, PicoRV32, ZipCPU), pure-Rust `vfe-rs` / `vfe-cpp` / `vfe-cs` parity suites, industry-standard formats, and reusable `vip/` QFL checkers.

All examples are executed continuously in CI via [`examples_suite.rs`](../crates/vf-cli/tests/examples_suite.rs), [`dsl_and_standards.rs`](../crates/vf-cli/tests/dsl_and_standards.rs), [`flagship_tracks.rs`](../crates/vf-cli/tests/flagship_tracks.rs), [`questa_deep_gaps.rs`](../crates/vf-cli/tests/questa_deep_gaps.rs), [`agentic_formal.rs`](../crates/vf-cli/tests/agentic_formal.rs), [`silicon_gauntlet.rs`](../crates/vf-cli/tests/silicon_gauntlet.rs), [`v1_platform_suite.rs`](../crates/vf-cli/tests/v1_platform_suite.rs), [`zipcpu_formal.rs`](../crates/vf-cli/tests/zipcpu_formal.rs), and [`questa_and_risc_cpus.rs`](../crates/vf-cli/tests/questa_and_risc_cpus.rs).

| # | Example | Feature / App | Expected Result |
|---|---------|---------------|-----------------|
| 01 | [`01_traffic_light_fsm`](01_traffic_light_fsm/) | FSM safety, cover & multi-task `.sby` | `PASS` / `PROVED` |
| 02 | [`02_skid_buffer_vip`](02_skid_buffer_vip/) | Elastic ready/valid skid buffer + `vip/vf_handshake.sv` + `$anyconst` scoreboard | `PROVED` + `COVER` |
| 03 | [`03_fifo_scoreboard_vip`](03_fifo_scoreboard_vip/) | Synchronous FIFO + `vip/vf_fifo_props.sv` data-integrity scoreboard | `PROVED` + `COVER` |
| 04 | [`04_axi4_lite_slave_vip`](04_axi4_lite_slave_vip/) | AMBA AXI4-Lite slave + 5-channel `vip/vf_axi4_lite.sv` monitor | `PROVED` |
| 05 | [`05_apb_bridge_vip`](05_apb_bridge_vip/) | AMBA APB master bridge + `vip/vf_apb.sv` monitor | `PROVED` |
| 06 | [`06_arbiter_liveness`](06_arbiter_liveness/) | 4-way Round-Robin safety + liveness vs Fixed-Priority starvation lasso | `PROVED`/`PASS` & `FAIL` lasso |
| 07 | [`07_uart_tx_sva`](07_uart_tx_sva/) | UART TX with multi-cycle concurrent SVA (`\|=>`, `\|-> ##10`, `disable iff`) | `PROVED` + `COVER` |
| 08 | [`08_pdr_credit_counter`](08_pdr_credit_counter/) | Non-inductive credit-flow invariant proved by IC3/PDR (`abc pdr`) | `PROVED` via PDR |
| 09 | [`09_slec_pipelined_mac`](09_slec_pipelined_mac/) | SLEC latency-aligned 3-stage pipelined MAC equivalence (`--latency-gold 3`) | `EQUIVALENT` & `NOT EQUIVALENT` |
| 10 | [`10_autocheck_packet_parser`](10_autocheck_packet_parser/) | AutoCheck zero-SVA bug hunting (OOB LUT, div-by-zero, `unique case`, FSM deadlock) | `BUG` (x4) & `SAFE` |
| 11 | [`11_covercheck_alu_ctrl`](11_covercheck_alu_ctrl/) | CoverCheck branch witnesses + unbounded dead-code unreachability proofs | `REACHABLE` + `UNREACHABLE` |
| 12 | [`12_connectivity_soc_pinmux`](12_connectivity_soc_pinmux/) | Connectivity Check CSV verification (mux, inverted IRQ, 1-cycle pipeline) | All 5 rules `PROVED` |
| 13 | [`13_secure_key_vault`](13_secure_key_vault/) | Secure Check Information Flow Tracking (isolation & `--declassify`) | `SECURE`, `LEAK`, `SECURE` |
| 14 | [`14_xcheck_dma_reset`](14_xcheck_dma_reset/) | X-Check 4-state X-propagation (missing reset vs controlling-0 masking) | `X-FREE` & `X-LEAK` |
| 15 | [`15_regcheck_uart_csr`](15_regcheck_uart_csr/) | Register Check CSR bank (RW, RO, W1C, W1S, WO, masks, non-aliasing) | All 16 checks `PASS` |
| 16 | [`16_cdc_async_bridge`](16_cdc_async_bridge/) | CDC / RDC structural analysis + formal Gray-code verification (`--gray`) | Clean `SAFE`/`GRAY PROVED` & buggy hazards |
| 17 | [`17_vacuity_detection`](17_vacuity_detection/) | PropCheck vacuity check catching assertions with unreachable guards | `NON-VACUOUS` & `VACUOUS` |
| 18 | [`18_vfc_contracts`](18_vfc_contracts/) | `.vfc` v1.0 Contract DSL (counter, FIFO scoreboard, key vault security + xfree, `emit-sva`) | `PROVED`, `REACHED`, `SECURE`, `X-FREE` |
| 19 | [`19_industry_standards`](19_industry_standards/) | IEEE 1800 SVA `bind`/`[*3]`/`until`, SystemRDL `.rdl`, IP-XACT `.xml`, SDC `.sdc`, Questa `.do` Tcl + SARIF/HTML | `PROVED` / `PASS` / `SAFE` |
| 20 | [`20_riscv_rv32i_formal`](20_riscv_rv32i_formal/) | Real 2-stage pipelined RV32I RISC-V Core verified via `.vfc` ISA contract + X-Check | `PROVED`, `X-FREE`, `REACHED` |
| 21 | [`21_questa_parity`](21_questa_parity/) | ISO 26262 `fault` (TMR/Parity), UPF `powercheck`, SLEC LPGC, APB3 `regcheck`, `deadend`, AutoCheck FSM livelock/unreachable/shift | `SAFE/MASKED`, `DETECTED`, `PASS`, `EQUIVALENT`, `DEAD-END` |
| 22 | [`22_dsl_vs_sva_showcase`](22_dsl_vs_sva_showcase/) | 3-Tier Side-by-Side `.vfc` DSL vs Traditional SVA (`handshake_pipe` → `packet_fifo` → `secure_crypto_engine`) | All 3 tiers `PROVED`, `NON-VACUOUS`, `X-FREE`, `SECURE` |
| 23 | [`23_silicon_gauntlet`](23_silicon_gauntlet/) | OpenTitan-style SV packages, 2D packed arrays, `interface`/`modport`, streaming & `case inside` | `PROVED`, `NON-VACUOUS`, `AutoCheck SAFE` |
| 24 | [`24_hierarchical_compose`](24_hierarchical_compose/) | Automated Assume-Guarantee blackbox composition (`compose`) & traceable `vplan.json` | Clean `PROVED` & bad-caller `FAILED` |
| 25 | [`25_zipcpu_formal`](25_zipcpu_formal/) | ZipCPU Formal Verification Corpus (12 iconic courseware & blog examples: native `.sby`/Verilog + `.vfc` DSL + `audit` + `compose`) | All 12 verified (`PROVED`, `NON-VACUOUS`, `AUDIT TRUSTWORTHY`, pitfalls caught) |
| 26 | [`26_questa_formal_and_risc_cpus`](26_questa_formal_and_risc_cpus/) | Real-World Questa Formal (`formal_axi` + `demofull.v`, ICCAD '24 `eXpect` + `easyaxil.v`) & RISC / RISC-V CPUs (37-op RV32I `YosysHQ/nerv` + `bitwuzla` `riscv-formal`, full 20-file OpenTitan `lowRISC/ibex_core` + `-D RVFI`, `ZipCPU` + exact Euclidean `div`) | All 5 targets verified (`PROVED`, `NON-VACUOUS`, `X-FREE`, up to `100%` mutation `AUDIT TRUSTWORTHY`) |
| 27 | [`27_industry_silicon_formal_benchmarks`](27_industry_silicon_formal_benchmarks/) | Industry Silicon Formal Benchmarks: OpenTitan JasperGold FPV (`prim_secded_39_32` ECC + `prim_arbiter_ppc`), `YosysHQ/picorv32` (3,040 LOC), `olofk/serv` bit-serial RISC-V CPU, ETH Zurich PULP `common_cells` (`cc_lzc`, Gray bijection/Hamming-1, `cc_fifo`), `ZipCPU/wb2axip` `axil2apb` bridge + Xilinx Vivado `xlnxdemo` bug hunt | All 5 targets verified (`PROVED`, `NON-VACUOUS`, `AUDIT TRUSTWORTHY`, Xilinx Vivado bug caught @ cycle 6) |
| 28 | [`28_extended_silicon_and_vfc_v1_1`](28_extended_silicon_and_vfc_v1_1/) | Extended Open-Source Silicon Benchmarks & `.vfc` v1.1 Showcase (`initstate`, `let`, `lemma`, `forall`, `>>>`, `zext`, `{N{...}}`, `ensure ... on <event>:`): Google/XLSynth `bedrock-rtl`, `ZipCPU/wbuart32` (`ufifo` + `txuartlite`), OpenHW `cv32e40p` (`popcnt`, `ff_one`, full 5-file `alu`), & `ZipCPU/div.v` v1.1 | All 4 suites verified (`PROVED`, `SBY PASS`, `NON-VACUOUS`, `AUDIT TRUSTWORTHY`, 100% mutation on `popcnt`) |
| 29 | [`29_crypto_streaming_and_sby_benchmarks`](29_crypto_streaming_and_sby_benchmarks/) | Crypto, AXI-Stream, OpenTitan Security Primitives & YosysHQ SBY Official Benchmarks: `alexforencich/verilog-axis` (`axis_register`, `axis_broadcast`), `secworks/aes` (FIPS-197 `aes_sbox` & `aes_inv_sbox` bijectivity / no-fixed-points), OpenTitan (`prim_fifo_sync`, `prim_onehot_enc`, `prim_onehot_check`), & `YosysHQ/sby` official puzzles + FIFO | All 4 suites verified (`PROVED`, `SBY PASS`, `NON-VACUOUS`, 101-cycle FIFO cover) |
| 30 | [`30_ecc_rvc_arbiter_and_crypto_formal`](30_ecc_rvc_arbiter_and_crypto_formal/) | OpenTitan SECDED ECC, Ibex RVC compressed decoder, PULP bit-ops (`lzc`/`popcount`), Forencich RR arbiter & Secworks ChaCha20 quarter-round (`.vfc` v1.1) | All 5 suites `PROVED` |
| 31 | [`31_litex_serv_axil_and_crc_formal`](31_litex_serv_axil_and_crc_formal/) | LiteX / SERV RISC-V ALU & compressed decoder, 5-channel AXI4-Lite register slice & IEEE 802.3 Ethernet CRC32 (`.vfc` v1.1) | All 3 suites `PROVED` |
| 32 | [`32_forencich_silicon_suite`](32_forencich_silicon_suite/) | Alex Forencich production FPGA/ASIC silicon suite (`axil_ram`, `axis_demux`/`cobs`, `uart_tx`/`rx`, `i2c_master`, `axis_eth_fcs`) | All 5 suites `PROVED` |
| 33 | [`33_wb2axip_gray_blake2s_and_cam_formal`](33_wb2axip_gray_blake2s_and_cam_formal/) | ZipCPU `wb2axip` (`sfifo`/`wbarbiter`), PULP 16-bit Gray-code bijection/Hamming-1, Secworks BLAKE2s G, OpenTitan PPC arbiter & Forencich CAM | All 5 suites `PROVED` |
| 34 | [`34_native_sby_sva_and_formal_compat`](34_native_sby_sva_and_formal_compat/) | 100% Native Upstream `.sby` & IEEE 1800 SVA compatibility (ZipCPU `wb2axip`, YosysHQ `fib.sby` unbounded `mode live` & `indinv`, OpenTitan concurrent SVA — zero `.vfc`) | All 3 suites `PASS` / `PROVED` |
| 35 | [`35_native_vs_vfc_gap_hunt`](35_native_vs_vfc_gap_hunt/) | Head-to-head Native Upstream Formal vs `.vfc` v1.1 (`wbarbiter`, `axilgpio`, OpenTitan `prim_arbiter_ppc`) | All 3 dual-verified `PROVED` |
| 36 | [`36_opentitan_native_reset_and_zipcpu_bridges`](36_opentitan_native_reset_and_zipcpu_bridges/) | `veloformal prove --reset` on uninitialized-reg OpenTitan native SVA (`prim_fifo_sync`, `prim_onehot_check`) & ZipCPU AXI4-Lite/APB bridges | All 4 dual-verified `PROVED` |
| 37 | [`37_bridges_security_counters_and_false_loop_hunt`](37_bridges_security_counters_and_false_loop_hunt/) | AXI4-Lite↔Wishbone bridges (`axilrd2wbsp`, `axilwr2wbsp`), OpenTitan `prim_count` & `prim_crc32`, ZipCPU `axisbroadcast` | All 5 verified `PROVED` |
| 38 | [`38_triple_native_vfc_and_cameo_formal`](38_triple_native_vfc_and_cameo_formal/) | Triple-mode verification: Native SVA vs `.vfc` v1.1 vs Cameo.Formal (`.cameo`) on OpenTitan `prim_arbiter_tree`, `prim_ascon_round`, ZipCPU `axilsafety` & `axisswitch` | All 4 triple-verified `PROVED` |
| 39 | [`39_rust_frontend_interconnect_10`](39_rust_frontend_interconnect_10/) | Pure-Rust `vfe-rs` frontend 10-target Interconnect & AXI-Stream gauntlet (Native + `.vfc` + `.cameo`) | All 10 targets `PROVED` |
| 40 | [`40_rust_frontend_security_pulp_10`](40_rust_frontend_security_pulp_10/) | Pure-Rust `vfe-rs` frontend 10-target OpenTitan security & PULP `common_cells` suite (`.vfc` + `.cameo`) | All 10 targets `PROVED` |
| 41 | [`41_rust_frontend_riscv_axi_10`](41_rust_frontend_riscv_axi_10/) | Pure-Rust `vfe-rs` frontend 10-target SERV RISC-V, AXI4 & telemetry suite (`.vfc` + `.cameo`) | All 10 targets `PROVED` |
| 42 | [`42_questa_sva_and_yosys_l2s_parity`](42_questa_sva_and_yosys_l2s_parity/) | Questa IEEE 1800 SVA (`throughout`, `accept_on`/`reject_on`, `first_match`, `intersect`, `within`, `#=#`, multi-step consequents across `rust`/`cpp`/`csharp`), unbounded `.sby` `mode live` (`l2s` + COI), bit-accurate X-Check shift/div0, & Questa `.do` Tcl `$var`/`\` | `PROVED`, `SBY [live] PASS` (unbounded), `X-FREE` & `X-LEAK` |

## Commands

Run from the repository root (replace `veloformal` with `cargo run --release -p vf-cli --` if not installed on `PATH`):

```bash
# 01: Traffic Light FSM (multi-task .sby: prove + bmc + cover)
veloformal sby examples/01_traffic_light_fsm/traffic_light.sby

# 02: Elastic Ready/Valid Skid Buffer + Formal VIP Handshake Checker
veloformal prove vip/vf_handshake.sv examples/02_skid_buffer_vip/skid_buffer.sv --top skid_buffer
veloformal cover vip/vf_handshake.sv examples/02_skid_buffer_vip/skid_buffer.sv --top skid_buffer

# 03: Synchronous FIFO + Reusable Formal VIP Scoreboard
veloformal prove vip/vf_fifo_props.sv examples/03_fifo_scoreboard_vip/sync_fifo_vip.sv --top sync_fifo_vip --engine auto

# 04: AMBA AXI4-Lite Slave + 5-Channel Formal VIP Monitor
veloformal prove vip/vf_handshake.sv vip/vf_axi4_lite.sv examples/04_axi4_lite_slave_vip/axi4_lite_slave.sv --top axi4_lite_slave

# 05: AMBA APB Bridge + Formal VIP APB Monitor
veloformal prove vip/vf_apb.sv examples/05_apb_bridge_vip/apb_bridge_vip.sv --top apb_bridge_vip

# 06: 4-Way Round-Robin Arbiter (Safety + Liveness) vs Fixed-Priority Starvation
veloformal prove examples/06_arbiter_liveness/rr_arbiter_4.sv
veloformal live  examples/06_arbiter_liveness/rr_arbiter_4.sv --depth 8
veloformal live  examples/06_arbiter_liveness/fixed_prio_starve.sv --depth 6 --vcd starve.vcd

# 07: UART Transmitter with Concurrent SVA Sequences
veloformal prove examples/07_uart_tx_sva/uart_tx.sv --engine auto
veloformal cover examples/07_uart_tx_sva/uart_tx.sv --depth 15

# 08: Non-Inductive Credit Flow Invariant (IC3/PDR)
veloformal sby examples/08_pdr_credit_counter/credit_flow.sby

# 09: SLEC 3-Stage Pipelined MAC Equivalence
veloformal equiv --gold examples/09_slec_pipelined_mac/mac_gold.sv --gate examples/09_slec_pipelined_mac/mac_pipe3.sv --latency-gold 3
veloformal equiv --gold examples/09_slec_pipelined_mac/mac_gold.sv --gate examples/09_slec_pipelined_mac/mac_pipe3_bug.sv --latency-gold 3 --vcd mac_bug.vcd

# 10: AutoCheck Push-Button RTL Bug Hunting (zero SVA!)
veloformal autocheck examples/10_autocheck_packet_parser/packet_parser_buggy.sv --fsm parse_state
veloformal autocheck examples/10_autocheck_packet_parser/packet_parser_fixed.sv --fsm parse_state

# 11: CoverCheck Reachable Branches & Unbounded Dead-Code Proofs
veloformal covercheck examples/11_covercheck_alu_ctrl/alu_controller.sv

# 12: Connectivity Check SoC Pinmux & Interrupt Router
veloformal connectivity examples/12_connectivity_soc_pinmux/soc_pinmux.sv --spec examples/12_connectivity_soc_pinmux/pinmux_rules.csv

# 13: Secure Check Hardware Key Vault (Information Flow Tracking)
veloformal secure examples/13_secure_key_vault/key_vault.sv --source root_key --target telemetry_out
veloformal secure examples/13_secure_key_vault/key_vault.sv --source root_key --target jtag_rdata
veloformal secure examples/13_secure_key_vault/key_vault.sv --source root_key --target jtag_rdata --declassify "jtag_unlocked && auth_ok"

# 14: X-Check 4-State Reset & X-Propagation Analysis
veloformal xcheck examples/14_xcheck_dma_reset/dma_channel.sv --target valid_out --target masked_data
veloformal xcheck examples/14_xcheck_dma_reset/dma_channel.sv --target status_out

# 15: Register Check Full UART CSR Bank
veloformal regcheck examples/15_regcheck_uart_csr/uart_csr.sv --spec examples/15_regcheck_uart_csr/uart_csr.csv

# 16: CDC / RDC Structural Analysis + Formal Gray-Code Proof
veloformal cdc examples/16_cdc_async_bridge/async_bridge.sv --gray wr_ptr_gray
veloformal cdc examples/16_cdc_async_bridge/async_bridge_buggy.sv

# 17: PropCheck Vacuity Detection
veloformal vacuity examples/17_vacuity_detection/arbiter_vacuous.sv

# 18: VeloFormal Contract DSL (.vfc v1.0) — Non-invasive RTL contracts + HTML dashboard + SVA export
veloformal contract examples/18_vfc_contracts/counter.sv --spec examples/18_vfc_contracts/counter.vfc -G MAX_VAL=5 --vacuity --report signoff.html
veloformal contract examples/18_vfc_contracts/fifo_rtl.sv --spec examples/18_vfc_contracts/fifo_contract.vfc
veloformal contract examples/13_secure_key_vault/key_vault.sv --spec examples/18_vfc_contracts/key_vault.vfc
veloformal emit-sva examples/18_vfc_contracts/counter.vfc --rtl examples/18_vfc_contracts/counter.sv -o counter_sva.sv
veloformal fmt examples/18_vfc_contracts/counter.vfc --check

# 19: Industry-Standard Questa Replacement (SVA bind/[*3]/until, SystemRDL, IP-XACT, SDC, Questa Tcl)
veloformal prove examples/19_industry_standards/sva_bind_and_rep.sv --top pulse_stretcher
veloformal regcheck examples/15_regcheck_uart_csr/uart_csr.sv --spec examples/19_industry_standards/uart_csr.rdl
veloformal regcheck examples/15_regcheck_uart_csr/uart_csr.sv --spec examples/19_industry_standards/uart_csr.xml
veloformal cdc examples/16_cdc_async_bridge/async_bridge_buggy.sv --sdc examples/19_industry_standards/async_bridge.sdc
veloformal tcl examples/19_industry_standards/questa_signoff.do --format sarif --report signoff.html

# 20: Real 2-Stage Pipelined RV32I RISC-V Core Formal ISA Verification + X-Check
veloformal contract examples/20_riscv_rv32i_formal/rv32i_core.sv --spec examples/20_riscv_rv32i_formal/rv32i_isa.vfc --report rv32i_signoff.html

# 25: ZipCPU Formal Verification Corpus (native .sby/Verilog + VeloFormal .vfc DSL + Trust Audit + Compose)
veloformal contract examples/25_zipcpu_formal/01_counter/counter_fixed.v --spec examples/25_zipcpu_formal/01_counter/counter.vfc --depth 25 --vacuity
veloformal contract examples/25_zipcpu_formal/06_reqarb/reqarb.v --no-formal --spec examples/25_zipcpu_formal/06_reqarb/reqarb.vfc --vacuity
veloformal prove examples/25_zipcpu_formal/11_sfifo/sfifo.v
veloformal contract examples/25_zipcpu_formal/11_sfifo/sfifo.v -G LGFLEN=2 --no-formal --spec examples/25_zipcpu_formal/11_sfifo/sfifo.vfc --engine pdr --vacuity
veloformal audit examples/25_zipcpu_formal/12_pitfalls/contradiction.v
veloformal compose examples/25_zipcpu_formal/12_pitfalls/skynet.v --top cyberdyne_systems --no-formal \
    --spec examples/25_zipcpu_formal/12_pitfalls/cyberdyne.vfc \
    --sub determine_fate_of_humanity=examples/25_zipcpu_formal/12_pitfalls/skynet.v:skynet:examples/25_zipcpu_formal/12_pitfalls/skynet.vfc

# 42: Questa IEEE 1800 SVA (`throughout`/`accept_on`/`reject_on`/`first_match`), Unbounded SBY `mode live` (`l2s`), Bit-Accurate X-Check & Questa `.do` Tcl
veloformal prove examples/42_questa_sva_and_yosys_l2s_parity/tx_burst_sva.sv --frontend rust
veloformal bmc   examples/42_questa_sva_and_yosys_l2s_parity/tx_burst_sva_buggy.sv --depth 6
veloformal sby   examples/42_questa_sva_and_yosys_l2s_parity/fair_arbiter_l2s.sby
veloformal xcheck examples/42_questa_sva_and_yosys_l2s_parity/xcheck_alu_shift.sv --target aligned_lsb
veloformal tcl   examples/42_questa_sva_and_yosys_l2s_parity/questa_tcl_parity.do

# Scalability & Sign-Off Coverage (Portfolio, Case-Splitting, COI Cache, Proof Core, Mutation Testing)
veloformal prove tests/verilog/pdr_non_inductive.sv --engine portfolio --cache-dir .vf-cache
veloformal prove examples/01_traffic_light_fsm/traffic_light.sv --case-split ew_car=0..1
veloformal proof-core examples/06_arbiter_liveness/rr_arbiter_4.sv
veloformal mutate examples/18_vfc_contracts/counter.sv --spec examples/18_vfc_contracts/counter.vfc -G MAX_VAL=5 --report mutate.html
```
