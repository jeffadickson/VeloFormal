use std::fs;
use std::path::PathBuf;
use std::process::Command;
use vf_ir::{ConstBits, Ff, Module, Property, PropertyKind, SignalKind};
use vf_smt::aiger::{bitblast_to_aig, parse_aiger_witness, CanonicalAig};
use vf_smt::btor2::parse_btor2_witness;

fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vf_yosys_eco_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).expect("mkdir");
    d
}

fn run_vf(args: &[&str]) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_veloformal");
    let out = Command::new(bin)
        .args(args)
        .output()
        .expect("run veloformal");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn kinduction_unique_simple_path_proves_non_inductive_unreachable_cycle() {
    // Classic Sheeran-Singh-Stålmarck simple-path benchmark: unreachable SAFE cycle `5 <-> 6`
    // with an input-gated transition `6 -> 7` (`assert cnt != 7`).
    // Plain k-induction fails for every k (`5 -> 6 -> 5 -> ... -> 6 -> 7`), whereas `--unique`
    // simple-path k-induction forbids repeating states and proves it unboundedly at k=3!
    let dir = tmp_dir("unique");
    let sv = dir.join("non_ind_cycle.sv");
    fs::write(
        &sv,
        r#"
module non_ind_cycle(input logic clk, input logic go);
    logic [2:0] cnt = 3'd0;
    always_ff @(posedge clk) begin
        if (cnt < 3'd3)
            cnt <= cnt + 3'd1;
        else if (cnt == 3'd3)
            cnt <= 3'd0;
        else if (cnt == 3'd5)
            cnt <= 3'd6;
        else if (cnt == 3'd6)
            cnt <= go ? 3'd7 : 3'd5;
        else
            cnt <= 3'd5;
    end
    always_comb assert (cnt != 3'd7);
endmodule
"#,
    )
    .unwrap();

    // Without `--unique`, k-induction at depth 5 cannot prove it (`UNKNOWN`).
    let (code_plain, out_plain, _) = run_vf(&[
        "prove",
        sv.to_str().unwrap(),
        "--engine",
        "kind",
        "--depth",
        "5",
    ]);
    assert_ne!(code_plain, 0, "expected plain k-ind to be UNKNOWN:\n{out_plain}");

    // With `--unique`, simple-path k-induction PROVES it unboundedly!
    let (code_uniq, out_uniq, err_uniq) = run_vf(&[
        "prove",
        sv.to_str().unwrap(),
        "--engine",
        "kind",
        "--depth",
        "6",
        "--unique",
    ]);
    assert_eq!(
        code_uniq, 0,
        "expected `--unique` k-ind to PROVE:\n{out_uniq}\n{err_uniq}"
    );
    assert!(out_uniq.contains("PROVED"), "{out_uniq}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn aiger19_export_roundtrip_and_witness_parsing() {
    let dir = tmp_dir("aig19");
    let sv = dir.join("cnt.sv");
    let aig_out = dir.join("cnt19.aig");
    fs::write(
        &sv,
        r#"
module cnt(input logic clk, input logic en);
    logic [1:0] q = 2'd0;
    always_ff @(posedge clk) if (en) q <= (q == 2'd2) ? 2'd0 : q + 2'd1;
    always_comb assert (q <= 2'd2);
endmodule
"#,
    )
    .unwrap();

    let (code, stdout, stderr) = run_vf(&[
        "dump-aiger",
        "--aiger19",
        sv.to_str().unwrap(),
        "-o",
        aig_out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "dump-aiger --aiger19 failed:\n{stdout}\n{stderr}");
    let bytes = fs::read(&aig_out).unwrap();
    let header_end = bytes.iter().position(|&b| b == b'\n').unwrap();
    let header = std::str::from_utf8(&bytes[..header_end]).unwrap();
    let parts: Vec<&str> = header.split_whitespace().collect();
    assert_eq!(parts[0], "aig");
    assert_eq!(parts[4], "0", "AIGER 1.9 header must have O=0: {header}");
    assert_eq!(parts.len(), 7, "AIGER 1.9 header must have B section: {header}");
    assert_eq!(parts[6], "1", "expected B=1 bad property: {header}");

    // Roundtrip parse AIGER 1.9 via `from_binary_aig`!
    let parsed = CanonicalAig::from_binary_aig(&bytes).expect("parse AIGER 1.9");
    assert_eq!(parsed.outputs.len(), 1);

    // Parse AIGER 1.9 witness format
    let wit_txt = "1\nb0\n00\n1\n1\n0\n.\n";
    let wit = parse_aiger_witness(wit_txt).expect("parse aiger witness");
    assert_eq!(wit.bad_indices, vec![0]);
    assert_eq!(wit.init_latches, "00");
    assert_eq!(wit.input_frames.len(), 3);

    // Parse BTOR2 witness format directly into `TraceFrame`s
    let mut m = Module::new("btor_wit");
    let en = m.add_signal("en", 1, false, SignalKind::Input);
    let q = m.add_signal("q", 2, false, SignalKind::Reg);
    let eq_e = m.sig_expr(q);
    let one = m.c_bool(true);
    let e_en = m.sig_expr(en);
    let c1 = m.c_u64(2, 1);
    let next_q = m.mux(e_en, c1, eq_e);
    m.ffs.push(Ff {
        signal: q,
        next: next_q,
        init: Some(ConstBits::zero(2)),
        clock: None,
        async_reset: None,
    });
    m.properties.push(Property {
        name: "p0".into(),
        kind: PropertyKind::Assert,
        cond: one,
        en: one,
        source: None,
    });
    let _ = bitblast_to_aig(&m).expect("aig");
    let btor_wit = "sat\nb0\n#0\n0 00 q\n@0\n0 1 en\n#1\n0 01 q\n@1\n0 0 en\n.\n";
    let frames = parse_btor2_witness(btor_wit, &m).expect("parse btor2 witness");
    assert_eq!(frames.len(), 2);
    assert!(frames[0].values.iter().any(|(n, v)| n == "en" && v.bits == "1"));
    assert!(frames[1].values.iter().any(|(n, v)| n == "q" && v.bits == "01"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sby_pycode_blocks_and_cutpoint_script_pass() {
    let dir = tmp_dir("sby_py");
    let sv = dir.join("py_dut.sv");
    let sby = dir.join("py_dut.sby");
    fs::write(
        &sv,
        r#"
module py_dut(input logic clk, input logic rst);
    logic [3:0] cnt = 4'd0;
    always_ff @(posedge clk) begin
        if (rst) cnt <= 4'd0;
        else if (cnt < 4'd5) cnt <= cnt + 4'd1;
    end
    always_comb assert (cnt <= 4'd5);
endmodule
"#,
    )
    .unwrap();
    fs::write(
        &sby,
        r#"
[tasks]
prf
bmc

[options]
--pycode-begin--
if "prf" in tags:
    output("mode prove")
    output("depth 6")
else:
    output("mode bmc")
    output("depth 6")
--pycode-end--

[engines]
smtbmc z3

[script]
read -formal py_dut.sv
prep -top py_dut

[files]
py_dut.sv
"#,
    )
    .unwrap();

    let (code, stdout, stderr) = run_vf(&["sby", sby.to_str().unwrap()]);
    assert_eq!(code, 0, "sby pycode failed:\n{stdout}\n{stderr}");
    assert!(stdout.contains("SBY [prf] PASS"), "{stdout}");
    assert!(stdout.contains("SBY [bmc] PASS"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn native_mcy_and_eqy_project_runners() {
    let dir = tmp_dir("mcy_eqy");
    let rtl = dir.join("adder.sv");
    let gate_ok = dir.join("adder_gate.sv");
    let gate_bad = dir.join("adder_bad.sv");
    let mcy = dir.join("adder.mcy");
    let eqy_ok = dir.join("adder_ok.eqy");
    let eqy_bad = dir.join("adder_bad.eqy");

    fs::write(
        &rtl,
        r#"
module adder(input logic [3:0] a, input logic [3:0] b, output logic [3:0] sum, output logic [3:0] x);
    assign sum = a + b;
    assign x = a ^ b;
`ifdef FORMAL
    always_comb begin
        assert (sum == (a + b));
        assert (x == (a ^ b));
    end
`endif
endmodule
"#,
    )
    .unwrap();
    fs::write(
        &gate_ok,
        r#"
module adder(input logic [3:0] a, input logic [3:0] b, output logic [3:0] sum, output logic [3:0] x);
    assign sum = b + a;
    assign x = (a | b) & ~(a & b);
endmodule
"#,
    )
    .unwrap();
    fs::write(
        &gate_bad,
        r#"
module adder(input logic [3:0] a, input logic [3:0] b, output logic [3:0] sum, output logic [3:0] x);
    assign sum = a + b;
    assign x = a | b;
endmodule
"#,
    )
    .unwrap();
    fs::write(
        &mcy,
        r#"
[options]
size 4
depth 2
min_score 50

[script]
read -formal adder.sv
prep -top adder

[files]
adder.sv
"#,
    )
    .unwrap();
    fs::write(
        &eqy_ok,
        r#"
[options]
depth 2

[gold]
read_verilog -sv adder.sv
prep -top adder

[gate]
read_verilog -sv adder_gate.sv
prep -top adder

[partition sum_part]
output sum

[partition xor_part]
output x

[strategy fast]
use sat
"#,
    )
    .unwrap();
    fs::write(
        &eqy_bad,
        r#"
[gold]
read_verilog -sv adder.sv
prep -top adder

[gate]
read_verilog -sv adder_bad.sv
prep -top adder

[partition sum_part]
output sum

[partition xor_part]
output x
"#,
    )
    .unwrap();

    // 1. Native `veloformal mcy`
    let (mc, mo, me) = run_vf(&["mcy", mcy.to_str().unwrap()]);
    assert_eq!(mc, 0, "mcy failed:\n{mo}\n{me}");
    assert!(mo.contains("MCY SUMMARY:"), "{mo}");

    // 2. Native `veloformal eqy` (partitioned pass)
    let (ec, eo, ee) = run_vf(&["eqy", eqy_ok.to_str().unwrap()]);
    assert_eq!(ec, 0, "eqy_ok failed:\n{eo}\n{ee}");
    assert!(eo.contains("EQY [sum_part] PASS"), "{eo}");
    assert!(eo.contains("EQY [xor_part] PASS"), "{eo}");

    // 3. Native `veloformal eqy` (partitioned partial fail: sum_part PASS, xor_part FAIL!)
    let (bc, bo, _) = run_vf(&["eqy", eqy_bad.to_str().unwrap()]);
    assert_ne!(bc, 0, "expected eqy_bad to FAIL:\n{bo}");
    assert!(bo.contains("EQY [sum_part] PASS"), "{bo}");
    assert!(bo.contains("EQY [xor_part] FAIL"), "{bo}");

    let _ = fs::remove_dir_all(&dir);
}
