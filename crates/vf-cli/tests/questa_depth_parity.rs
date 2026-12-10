use std::fs;
use std::path::PathBuf;
use std::process::Command;
use vf_apps::cdc::{run_cdc_analysis, CdcConfig, CdcDmuxCheck, GrayStatus};
use vf_apps::power::{parse_upf_str, run_powercheck, PowerCheckConfig, PowerStatus};
use vf_apps::regcheck::{parse_ipxact_str, run_regcheck, RegBusConfig, RegCheckStatus};
use vf_ir::passes::{async2sync, sync_single_clock_props};
use vf_slang::{compile_to_ir, CompileOptions};

fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vf_questa_depth_{tag}_{}", std::process::id()));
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
fn bounded_sva_always_eventually_and_nexttime_range() {
    let dir = tmp_dir("bsva");
    let sv_ok = dir.join("bsva_ok.sv");
    let sv_bad = dir.join("bsva_bad.sv");

    // 3-cycle pulse generator: after `go` in IDLE, `busy` stays 1 for cycles [1:2] (`always [1:2] busy`),
    // `done` asserts within [1:3] (`s_eventually [1:3] done`), and `done` holds at exact `nexttime [3] done`!
    fs::write(
        &sv_ok,
        r#"
module bsva_ok(input logic clk, input logic go);
    logic [1:0] cnt = 2'd0;
    always_ff @(posedge clk) begin
        if (cnt == 2'd0 && go) cnt <= 2'd1;
        else if (cnt == 2'd1)  cnt <= 2'd2;
        else if (cnt == 2'd2)  cnt <= 2'd3;
        else if (cnt == 2'd3)  cnt <= 2'd0;
    end
    wire busy = (cnt == 2'd1) || (cnt == 2'd2);
    wire done = (cnt == 2'd3);

    ap_alw: assert property (@(posedge clk) (cnt == 2'd0 && go) |-> s_always [1:2] busy);
    ap_ev:  assert property (@(posedge clk) (cnt == 2'd0 && go) |-> s_eventually [1:3] done);
    ap_nxt: assert property (@(posedge clk) (cnt == 2'd0 && go) |-> nexttime [3] done);
endmodule
"#,
    )
    .unwrap();

    // Buggy: `done` happens at cycle 3, so `s_eventually [1:2] done` MUST FAIL!
    fs::write(
        &sv_bad,
        r#"
module bsva_bad(input logic clk, input logic go);
    logic [1:0] cnt = 2'd0;
    always_ff @(posedge clk) begin
        if (cnt == 2'd0 && go) cnt <= 2'd1;
        else if (cnt == 2'd1)  cnt <= 2'd2;
        else if (cnt == 2'd2)  cnt <= 2'd3;
        else if (cnt == 2'd3)  cnt <= 2'd0;
    end
    wire done = (cnt == 2'd3);
    ap_ev_too_tight: assert property (@(posedge clk) (cnt == 2'd0 && go) |-> s_eventually [1:2] done);
endmodule
"#,
    )
    .unwrap();

    for fe in ["rust", "cpp", "csharp"] {
        let (code, stdout, stderr) = run_vf(&[
            "prove",
            sv_ok.to_str().unwrap(),
            "--frontend",
            fe,
            "--engine",
            "auto",
        ]);
        assert_eq!(code, 0, "[{fe}] bsva_ok failed:\n{stdout}\n{stderr}");
        assert!(stdout.contains("PROVED"), "[{fe}] {stdout}");
    }

    let (bc, bo, _) = run_vf(&["bmc", sv_bad.to_str().unwrap(), "--depth", "6"]);
    assert_ne!(bc, 0, "expected bsva_bad to FAIL:\n{bo}");
    assert!(bo.contains("FAIL"), "{bo}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn slec_synchronized_cutpoint_proves_and_catches_bad_cutpoint() {
    let dir = tmp_dir("slec_cp");
    let gold = dir.join("gold.sv");
    let gate_ok = dir.join("gate_ok.sv");
    let gate_bad = dir.join("gate_bad.sv");

    fs::write(
        &gold,
        r#"
module pipe(input logic [7:0] a, input logic [7:0] b, output logic [7:0] y);
    wire [7:0] mid = a ^ b;
    assign y = mid + 8'd1;
endmodule
"#,
    )
    .unwrap();
    fs::write(
        &gate_ok,
        r#"
module pipe(input logic [7:0] a, input logic [7:0] b, output logic [7:0] y);
    wire [7:0] mid = (a | b) & ~(a & b);
    assign y = 8'd1 + mid;
endmodule
"#,
    )
    .unwrap();
    fs::write(
        &gate_bad,
        r#"
module pipe(input logic [7:0] a, input logic [7:0] b, output logic [7:0] y);
    wire [7:0] mid = a | b;
    assign y = mid + 8'd1;
endmodule
"#,
    )
    .unwrap();

    let (ok_c, ok_o, ok_e) = run_vf(&[
        "equiv",
        "--gold",
        gold.to_str().unwrap(),
        "--gate",
        gate_ok.to_str().unwrap(),
        "--cutpoint",
        "mid",
    ]);
    assert_eq!(ok_c, 0, "slec cutpoint ok failed:\n{ok_o}\n{ok_e}");
    assert!(ok_o.contains("EQUIVALENT"), "{ok_o}");

    let (bad_c, bad_o, _) = run_vf(&[
        "equiv",
        "--gold",
        gold.to_str().unwrap(),
        "--gate",
        gate_bad.to_str().unwrap(),
        "--cutpoint",
        "mid",
    ]);
    assert_ne!(bad_c, 0, "expected bad cutpoint driver to FAIL:\n{bad_o}");
    assert!(bad_o.contains("equiv_cutpoint_mid"), "{bad_o}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn regcheck_mixed_field_ipxact_and_cdc_dmux_and_upf21_power_corruption() {
    let dir = tmp_dir("apps_depth");

    // 1. Mixed-field CSR (bits [3:0] RW, bits [7:4] RO fixed 4'hA) parsed from IP-XACT XML!
    let csr_sv = dir.join("mixed_csr.sv");
    fs::write(
        &csr_sv,
        r#"
module mixed_csr(
    input  logic       clk,
    input  logic       rst,
    input  logic       wr_en,
    input  logic       rd_en,
    input  logic [3:0] addr,
    input  logic [7:0] wdata,
    output logic [7:0] rdata
);
    logic [3:0] ctrl_rw;
    always_ff @(posedge clk) begin
        if (rst) ctrl_rw <= 4'h3;
        else if (wr_en && addr == 4'h0) ctrl_rw <= wdata[3:0];
    end
    assign rdata = (addr == 4'h0) ? {4'hA, ctrl_rw} : 8'h00;
endmodule
"#,
    )
    .unwrap();
    let ipxact = r#"
<ipxact:memoryMap>
  <ipxact:register>
    <ipxact:name>CTRL_STAT</ipxact:name>
    <ipxact:addressOffset>0x0</ipxact:addressOffset>
    <ipxact:size>8</ipxact:size>
    <ipxact:field>
      <ipxact:name>ctrl</ipxact:name>
      <ipxact:bitOffset>0</ipxact:bitOffset>
      <ipxact:bitWidth>4</ipxact:bitWidth>
      <ipxact:resetValue>0x3</ipxact:resetValue>
      <ipxact:access>read-write</ipxact:access>
    </ipxact:field>
    <ipxact:field>
      <ipxact:name>rev_id</ipxact:name>
      <ipxact:bitOffset>4</ipxact:bitOffset>
      <ipxact:bitWidth>4</ipxact:bitWidth>
      <ipxact:resetValue>0xA</ipxact:resetValue>
      <ipxact:access>read-only</ipxact:access>
    </ipxact:field>
  </ipxact:register>
</ipxact:memoryMap>
"#;
    let specs = parse_ipxact_str(ipxact).expect("parse mixed IP-XACT");
    assert_eq!(specs[0].reset, 0xA3, "field resetValues must be shifted accurately");
    assert_eq!(specs[0].fields.len(), 2);
    let mut csr_m = compile_to_ir(&CompileOptions::for_files(vec![csr_sv.clone()])).unwrap();
    sync_single_clock_props(&mut csr_m);
    let findings = run_regcheck(&csr_m, &specs, &RegBusConfig::default()).expect("regcheck");
    assert!(
        findings.iter().all(|f| matches!(f.status, RegCheckStatus::Pass)),
        "expected all mixed-field CSR checks to PASS, got {findings:?}"
    );

    // 2. Formal CDC DMUX stability check: `en_sync` arrives 1 cycle after `data_q` is latched,
    //    holding `data_bus` completely stable across the capture window -> PROVED!
    let dmux_sv = dir.join("cdc_dmux.sv");
    fs::write(
        &dmux_sv,
        r#"
module cdc_dmux(
    input logic clk, input logic rst, input logic load, input logic [7:0] din,
    output logic en_sync, output logic [7:0] data_bus
);
    logic en_q = 1'b0;
    logic en_s = 1'b0;
    logic [7:0] data_q = 8'd0;
    always_ff @(posedge clk) begin
        if (rst) begin
            en_q <= 1'b0;
            en_s <= 1'b0;
            data_q <= 8'd0;
        end else begin
            en_s <= en_q;
            if (load && !en_q && !en_s) begin
                data_q <= din;
                en_q <= 1'b1;
            end else begin
                en_q <= 1'b0;
            end
        end
    end
    assign en_sync = en_s;
    assign data_bus = data_q;
endmodule
"#,
    )
    .unwrap();
    let dmux_raw = compile_to_ir(&CompileOptions::for_files(vec![dmux_sv.clone()])).unwrap();
    let cdc_rep = run_cdc_analysis(
        &dmux_raw,
        &CdcConfig {
            dmux_checks: vec![CdcDmuxCheck {
                en_sig: "en_sync".into(),
                data_sig: "data_bus".into(),
            }],
            ..Default::default()
        },
    )
    .expect("cdc dmux");
    assert_eq!(cdc_rep.dmux_results.len(), 1);
    assert!(
        matches!(cdc_rep.dmux_results[0].status, GrayStatus::Proved),
        "expected DMUX stability PROVED, got {:?}",
        cdc_rep.dmux_results[0].status
    );

    // 3. UPF 2.1/3.0 `set_level_shifter` + `add_power_state` parsing & power-down corruption in retention!
    let upf_txt = r#"
create_power_domain PD_CORE -elements {cfg_reg}
set_level_shifter ls_core -domain PD_CORE -rule both -elements {cfg_reg}
add_power_state PD_CORE -state ON -logic_expr {!pd_off}
add_power_state PD_CORE -state OFF -logic_expr {pd_off}
set_retention ret_cfg -domain PD_CORE -elements {cfg_reg}
set_retention_control ret_cfg -domain PD_CORE -save_signal {save high} -restore_signal {restore high}
"#;
    let upf = parse_upf_str(upf_txt).expect("parse UPF 2.1/3.0");
    assert_eq!(upf.level_shifters.len(), 1);
    assert_eq!(upf.power_states.len(), 2);

    // Unretained register that ignores `restore` MUST fail when `--pd-off PD_CORE=pd_off` injects corruption!
    let ret_bug_sv = dir.join("ret_no_hw.sv");
    fs::write(
        &ret_bug_sv,
        r#"
module ret_no_hw(
    input logic clk, input logic rst, input logic pd_off,
    input logic save, input logic restore, input logic wr, input logic [3:0] d,
    output logic [3:0] cfg_reg
);
    always_ff @(posedge clk) begin
        if (rst) cfg_reg <= 4'd0;
        else if (wr && !pd_off) cfg_reg <= d;
    end
endmodule
"#,
    )
    .unwrap();
    let mut ret_m = compile_to_ir(&CompileOptions::for_files(vec![ret_bug_sv])).unwrap();
    sync_single_clock_props(&mut ret_m);
    if ret_m.ffs.iter().any(|f| f.async_reset.is_some()) {
        async2sync(&mut ret_m);
    }
    let p_findings = run_powercheck(
        &ret_m,
        &upf,
        &PowerCheckConfig {
            pd_off: vec![("PD_CORE".into(), "pd_off".into())],
            ..Default::default()
        },
    )
    .expect("powercheck");
    assert!(
        p_findings.iter().any(|f| f.check == "retention_save_restore"
            && matches!(f.status, PowerStatus::Fail { .. })),
        "expected power-down corruption to catch missing retention HW, got {p_findings:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}
