# Questa Formal (.do) verification script — modeled after KastnerRG/formal_axi/qverify/run_formal.do
# 1. Run unmodified UCSD KastnerRG/formal_axi 5-channel AXI4 FVIP against axi4_sub_dut
vlog -sv pkg_axi_fvip.sv axi4_sub_dut.sv axi4_formal_top.sv
formal compile -d axi4_formal_top
netlist clock clk
netlist reset rstn -active_low
formal verify -depth 12
# 2. Run the non-invasive VeloFormal .vfc contract on axi4_sub_dut
formal compile -d axi4_sub_dut axi4_sub_dut.sv
formal contract axi4_sub.vfc -depth 10
# Note: For unmodified ZipCPU/wb2axip demofull.v + KastnerRG/formal_axi FVIP, run:
#   veloformal prove pkg_axi_fvip.sv demofull.v axi_addr.v skidbuffer.v axi4_demofull_top.sv -I . --top axi4_demofull_top --no-formal --depth 10
