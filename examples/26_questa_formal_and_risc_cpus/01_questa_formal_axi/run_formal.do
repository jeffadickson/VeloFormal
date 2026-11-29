# Questa Formal (.do) verification script — modeled after KastnerRG/formal_axi/qverify/run_formal.do
vlog -sv pkg_axi_fvip.sv axi4_sub_dut.sv axi4_formal_top.sv
formal compile -d axi4_formal_top
netlist clock clk
netlist reset rstn -active_low
formal verify -depth 12
# Also run the non-invasive VeloFormal .vfc contract on axi4_sub_dut
formal compile -d axi4_sub_dut axi4_sub_dut.sv
formal contract axi4_sub.vfc -depth 10
