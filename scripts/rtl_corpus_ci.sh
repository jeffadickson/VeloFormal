#!/usr/bin/env bash
# Pinned open-source SystemVerilog/Verilog RTL corpus regression harness for VeloFormal CI.
# Verifies `inspect` + `dump-btor2` across 30 representative modules from 7 real-world RTL repos,
# plus unbounded `prove` on 6 formally-annotated ZipCPU/wb2axip modules.
set -euo pipefail

VF="${VF_BIN:-./target/release/veloformal}"
if [ ! -x "$VF" ]; then
  VF="./target/debug/veloformal"
fi
if [ ! -x "$VF" ]; then
  echo "error: veloformal binary not found (set VF_BIN or run cargo build)" >&2
  exit 1
fi

CORPUS_DIR="${CORPUS_DIR:-/tmp/vf_rtl_corpus_ci}"
mkdir -p "$CORPUS_DIR"

fetch_pinned() {
  local name="$1"
  local url="$2"
  local sha="$3"
  local dest="$CORPUS_DIR/$name"
  if [ -d "$dest/.git" ] && [ "$(git -C "$dest" rev-parse HEAD 2>/dev/null || true)" = "$sha" ]; then
    return 0
  fi
  rm -rf "$dest"
  mkdir -p "$dest"
  git -C "$dest" init -q
  git -C "$dest" remote add origin "$url"
  git -C "$dest" fetch --depth 1 -q origin "$sha"
  git -C "$dest" checkout -q FETCH_HEAD
}

echo "=== Fetching pinned open-source RTL corpus into $CORPUS_DIR ==="
fetch_pinned common_cells     https://github.com/pulp-platform/common_cells.git     e73baaec2ca665cd80c3c384e9258e35242b829c
fetch_pinned verilog-axis     https://github.com/alexforencich/verilog-axis.git     48ff7a7e2ef782cf778d47910cf85835c64b1bce
fetch_pinned wb2axip          https://github.com/ZipCPU/wb2axip.git                 2e8d3bc2d26ddc33d1881022a2a2b9d3f0c16b9b
fetch_pinned ibex             https://github.com/lowRISC/ibex.git                   a99f3d294090e3b975d66d7a1c4c0e9b13c754e8
fetch_pinned verilog-axi      https://github.com/alexforencich/verilog-axi.git      516bd5dadc3365b7f9e225d2af8fe0b8d804fe53
fetch_pinned picorv32         https://github.com/YosysHQ/picorv32.git               ef203c2b0a3fb793280f5114941416c425c5b461
fetch_pinned verilog-ethernet https://github.com/alexforencich/verilog-ethernet.git 77320a9471d19c7dd383914bc049e02d9f4f1ffb

PASS=0
FAIL=0

check_mod() {
  local label="$1"; shift
  local top="$1"; shift
  if $VF inspect --top "$top" "$@" --format json >/dev/null && \
     $VF dump-btor2 --top "$top" "$@" >/dev/null; then
    printf "  [PASS] %s\n" "$label"
    PASS=$((PASS + 1))
  else
    printf "  [FAIL] %s\n" "$label" >&2
    FAIL=$((FAIL + 1))
  fi
}

check_prove() {
  local label="$1"; shift
  local top="$1"; shift
  if $VF prove --top "$top" "$@" | grep -q "PROVED"; then
    printf "  [PROVED] %s\n" "$label"
    PASS=$((PASS + 1))
  else
    printf "  [FAIL-PROVE] %s\n" "$label" >&2
    FAIL=$((FAIL + 1))
  fi
}

CC="$CORPUS_DIR/common_cells"
AXIS="$CORPUS_DIR/verilog-axis/rtl"
WB="$CORPUS_DIR/wb2axip"
IBEX="$CORPUS_DIR/ibex"
PRIM="$IBEX/vendor/lowrisc_ip/ip/prim/rtl"
DV="$(dirname "$(find "$IBEX" -name 'dv_fcov_macros.svh' | head -n 1)")"
AXI="$CORPUS_DIR/verilog-axi/rtl"
PICO="$CORPUS_DIR/picorv32/picorv32.v"
ETH="$CORPUS_DIR/verilog-ethernet/rtl"

echo "=== 1. pulp-platform/common_cells ==="
check_mod "common_cells/cc_counter"       cc_counter       -I "$CC/include" "$CC/src/cc_delta_counter.sv" "$CC/src/cc_counter.sv"
check_mod "common_cells/cc_fifo"          cc_fifo          -I "$CC/include" "$CC/src/cc_pkg.sv" "$CC/src/cc_fifo.sv"
check_mod "common_cells/cc_lfsr_8bit"     cc_lfsr_8bit     -I "$CC/include" "$CC/src/cc_lfsr_8bit.sv"
check_mod "common_cells/cc_lzc"           cc_lzc           -I "$CC/include" "$CC/src/cc_pkg.sv" "$CC/src/cc_lzc.sv"

echo "=== 2. alexforencich/verilog-axis ==="
check_mod "verilog-axis/priority_encoder" priority_encoder "$AXIS/priority_encoder.v"
check_mod "verilog-axis/arbiter"          arbiter          "$AXIS/priority_encoder.v" "$AXIS/arbiter.v"
check_mod "verilog-axis/axis_fifo"        axis_fifo        "$AXIS/axis_fifo.v"
check_mod "verilog-axis/axis_frame_len"   axis_frame_len   "$AXIS/axis_frame_len.v"

echo "=== 3. ZipCPU/wb2axip (inspect + btor2 + unbounded prove) ==="
check_prove "wb2axip/skidbuffer"          skidbuffer       -DSKIDBUFFER "$WB/rtl/skidbuffer.v"
check_prove "wb2axip/sfifo"               sfifo            "$WB/rtl/sfifo.v"
check_prove "wb2axip/axi_addr"            axi_addr         "$WB/rtl/axi_addr.v"
check_prove "wb2axip/addrdecode"          addrdecode       -DADDRDECODE "$WB/rtl/addrdecode.v"
check_prove "wb2axip/apbslave"            apbslave         "$WB/bench/formal/fapb_slave.v" "$WB/rtl/apbslave.v"
check_prove "wb2axip/wbc2pipeline"        wbc2pipeline     "$WB/bench/formal/fwbc_slave.v" "$WB/bench/formal/fwb_master.v" "$WB/rtl/wbc2pipeline.v"

echo "=== 4. lowRISC/ibex ==="
check_mod "ibex/ibex_compressed_decoder"  ibex_compressed_decoder -I "$PRIM" -I "$IBEX/rtl" -I "$DV" "$IBEX/rtl/ibex_pkg.sv" "$IBEX/rtl/ibex_compressed_decoder.sv"
check_mod "ibex/ibex_alu"                 ibex_alu                -I "$PRIM" -I "$IBEX/rtl" -I "$DV" "$IBEX/rtl/ibex_pkg.sv" "$IBEX/rtl/ibex_alu.sv"
check_mod "ibex/ibex_decoder"             ibex_decoder            -I "$PRIM" -I "$IBEX/rtl" -I "$DV" "$IBEX/rtl/ibex_pkg.sv" "$IBEX/rtl/ibex_cheriot_pkg.sv" "$IBEX/rtl/ibex_decoder.sv"
check_mod "ibex/ibex_csr"                 ibex_csr                -I "$PRIM" -I "$IBEX/rtl" -I "$DV" "$IBEX/rtl/ibex_pkg.sv" "$IBEX/rtl/ibex_csr.sv"
check_mod "ibex/ibex_multdiv_fast"        ibex_multdiv_fast       -I "$PRIM" -I "$IBEX/rtl" -I "$DV" "$IBEX/rtl/ibex_pkg.sv" "$IBEX/rtl/ibex_multdiv_fast.sv"
check_mod "ibex/ibex_pmp"                 ibex_pmp                -I "$PRIM" -I "$IBEX/rtl" -I "$DV" "$IBEX/rtl/ibex_pkg.sv" "$IBEX/rtl/ibex_pmp.sv"

echo "=== 5. OpenTitan prim (crypto & security) ==="
check_mod "opentitan/prim_keccak"         prim_keccak      -I "$PRIM" -I "$DV" "$PRIM/prim_util_pkg.sv" "$PRIM/prim_keccak.sv"
check_mod "opentitan/prim_prince"         prim_prince      -I "$PRIM" -I "$DV" "$PRIM/prim_util_pkg.sv" "$PRIM/prim_cipher_pkg.sv" "$PRIM/prim_prince.sv"
check_mod "opentitan/prim_present"        prim_present     -I "$PRIM" -I "$DV" "$PRIM/prim_util_pkg.sv" "$PRIM/prim_cipher_pkg.sv" "$PRIM/prim_present.sv"
check_mod "opentitan/prim_lfsr"           prim_lfsr        -I "$PRIM" -I "$DV" "$PRIM/prim_util_pkg.sv" "$PRIM/prim_lfsr.sv"
check_mod "opentitan/prim_arbiter_ppc"    prim_arbiter_ppc -I "$PRIM" -I "$DV" "$PRIM/prim_util_pkg.sv" "$PRIM/prim_leading_one_ppc.sv" "$PRIM/prim_arbiter_ppc.sv"

echo "=== 6. alexforencich/verilog-axi ==="
check_mod "verilog-axi/axi_ram"           axi_ram          "$AXI/axi_ram.v"
check_mod "verilog-axi/axi_dma_wr"        axi_dma_wr       "$AXI/axi_dma_wr.v"
check_mod "verilog-axi/axi_cdma"          axi_cdma         "$AXI/axi_cdma.v"

echo "=== 7. YosysHQ/picorv32 & alexforencich/verilog-ethernet ==="
check_mod "picorv32/picorv32"             picorv32         "$PICO"
check_mod "verilog-ethernet/axis_gmii_tx" axis_gmii_tx     "$ETH/lfsr.v" "$ETH/axis_gmii_tx.v"
check_mod "verilog-ethernet/xgmii_enc_64" xgmii_baser_enc_64 "$ETH/xgmii_baser_enc_64.v"
check_mod "verilog-ethernet/eth_mac_1g"   eth_mac_1g       "$ETH/lfsr.v" "$ETH/axis_gmii_tx.v" "$ETH/axis_gmii_rx.v" "$ETH/eth_mac_1g.v"

echo "========================================"
echo "RTL Corpus Summary: $PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
