use std::fs;
use std::path::PathBuf;
use vf_apps::connectivity::parse_simple_cond;
use vf_apps::xcheck::{run_xcheck, XCheckConfig, XStatus};
use vf_engine::bmc::{run_bmc, BmcConfig, BmcOutcome};
use vf_engine::kind::{run_kinduction, ProveConfig, ProveOutcome};
use vf_engine::live::{run_klive, run_l2s, LiveConfig, LiveOutcome};
use vf_engine::pdr::{run_pdr, PdrConfig};
use vf_engine::portfolio::{run_case_split, CaseSplitSpec, PortfolioConfig};
use vf_ir::passes::{async2sync, sync_single_clock_props};
use vf_ir::{ConstBits, ExprKind, Ff, Module, Property, PropertyKind, SignalKind};
use vf_slang::{compile_to_ir, CompileOptions};

fn write_temp_sv(tag: &str, sv: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("vf_parity_regressions");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(format!("{tag}_{}.sv", std::process::id()));
    fs::write(&path, sv).expect("write temp sv");
    path
}

fn compile_sv(tag: &str, sv: &str) -> Module {
    let p = write_temp_sv(tag, sv);
    let mut opts = CompileOptions::for_files(vec![p.clone()]);
    opts.formal_mode = true;
    let mut m = compile_to_ir(&opts).expect("compile sv");
    let _ = fs::remove_file(&p);
    sync_single_clock_props(&mut m);
    if m.ffs.iter().any(|f| f.async_reset.is_some()) {
        async2sync(&mut m);
    }
    m
}

#[test]
fn sva_multistep_consequent_catches_intermediate_failure() {
    // `req |-> ##1 mid ##1 ack` MUST fail when `req` fires and `mid` is 0 on the next cycle!
    let sv = r#"
module m_mid_fail(input logic clk, input logic req);
    logic mid = 1'b0;
    logic ack = 1'b1;
    always_ff @(posedge clk) begin
        mid <= 1'b0;
        ack <= 1'b1;
    end
    ap_seq: assert property (@(posedge clk) req |-> ##1 mid ##1 ack);
endmodule
"#;
    let m = compile_sv("sva_mid_fail", sv);
    let out = run_bmc(
        &m,
        &BmcConfig {
            depth: 6,
            ..Default::default()
        },
    )
    .expect("bmc");
    assert!(
        matches!(out, BmcOutcome::Fail { .. }),
        "expected multi-step consequent to FAIL when intermediate `mid` is 0, got {out:?}"
    );
}

#[test]
fn sva_throughout_and_accept_reject_on_semantics() {
    // 1. `req |-> (busy throughout (##2 ack))` must FAIL if `busy` drops at t+1 even when `busy` & `ack` hold at t+2!
    let sv_bad_throughout = r#"
module m_throughout_bad(input logic clk, input logic req);
    logic [1:0] cnt = 2'd0;
    logic busy, ack;
    always_ff @(posedge clk) begin
        if (req && cnt == 2'd0) cnt <= 2'd1;
        else if (cnt == 2'd1) cnt <= 2'd2;
        else if (cnt == 2'd2) cnt <= 2'd0;
    end
    assign busy = (cnt != 2'd1); // drops on cycle t+1!
    assign ack  = (cnt == 2'd2);
    ap_th: assert property (@(posedge clk) (req && cnt == 2'd0) |-> (busy throughout (##2 ack)));
endmodule
"#;
    let m_bad = compile_sv("sva_th_bad", sv_bad_throughout);
    let out_bad = run_bmc(
        &m_bad,
        &BmcConfig {
            depth: 6,
            ..Default::default()
        },
    )
    .expect("bmc");
    assert!(
        matches!(out_bad, BmcOutcome::Fail { .. }),
        "expected `busy throughout (##2 ack)` to FAIL when `busy` drops at t+1, got {out_bad:?}"
    );

    // 2. `accept_on(rst)` vacuously accepts when `rst == 1`; `reject_on(err)` fails when `err == 1`.
    let sv_acc_rej = r#"
module m_acc_rej(input logic clk, input logic rst, input logic err);
    logic ok = 1'b1;
    always_ff @(posedge clk) begin
        if (rst) ok <= 1'b0;
        else ok <= 1'b1;
    end
    // Passes because whenever ok == 0, rst was asserted (here accept_on(rst || !ok) passes).
    ap_acc: assert property (@(posedge clk) accept_on(!ok) ok);
    // Must fail because `err` can be 1!
    ap_rej: assert property (@(posedge clk) reject_on(err) 1'b1);
endmodule
"#;
    let m_ar = compile_sv("sva_acc_rej", sv_acc_rej);
    let out_ar = run_bmc(
        &m_ar,
        &BmcConfig {
            depth: 4,
            ..Default::default()
        },
    )
    .expect("bmc");
    match out_ar {
        BmcOutcome::Fail { property, .. } => {
            assert!(
                property.contains("ap_rej") || !property.contains("ap_acc"),
                "expected reject_on to fail (not accept_on), got `{property}`"
            );
        }
        other => panic!("expected reject_on to fail, got {other:?}"),
    }
}

#[test]
fn rtl_shift_truncation_nba_blocking_and_reversed_async_reset() {
    // Tests:
    // 1. Wide shift amount `4'b1010 << 8'd16` must be `4'b0000` (not truncated to `<< 0`).
    // 2. Blocking + NBA on same FF: `a = a + 1; a <= a + 2;` increments by 3 (not 4!).
    // 3. Reversed async reset sensitivity `@(negedge rst_n or posedge clk)` with inverted `if (rst_n) normal else reset`.
    let sv = r#"
module m_rtl_fixes(
    input logic clk,
    input logic rst_n,
    input logic [7:0] sh
);
    logic [3:0] shifted;
    assign shifted = 4'b1010 << sh;

    logic [7:0] a = 8'd0;
    always_ff @(posedge clk) begin
        if (!rst_n) begin
            a <= 8'd0;
        end else if (a < 8'd100) begin
            a = a + 8'd1;
            a <= a + 8'd2;
        end
    end

    logic [3:0] r = 4'd0;
    always_ff @(negedge rst_n or posedge clk) begin
        if (rst_n)
            r <= r + 4'd1;
        else
            r <= 4'd5;
    end

    always_comb begin
        if (sh == 8'd16)
            assert (shifted == 4'd0);
        if (!rst_n)
            assert (r == 4'd5);
    end
    always_ff @(posedge clk) begin
        if (!$initstate && $past(rst_n) && rst_n && $past(a) == 8'd0)
            assert (a == 8'd3);
    end
endmodule
"#;
    let m = compile_sv("rtl_fixes", sv);
    let res = run_kinduction(
        &m,
        &ProveConfig {
            max_k: 6,
            ..Default::default()
        },
    )
    .expect("kind");
    assert!(
        matches!(res, ProveOutcome::Proved { .. }),
        "expected all RTL fixes to PROVE, got {res:?}"
    );
}

#[test]
fn case_split_on_time_varying_input_catches_cross_cycle_bug() {
    // Bug only triggers when `op` transitions `0 -> 1` across consecutive cycles!
    // Unsound case-splitting that freezes `G(op == val)` would falsely PROVE this;
    // sound obligation-gated splitting MUST catch the bug!
    let sv = r#"
module m_split_bug(input logic clk, input logic op);
    logic saw_zero = 1'b0;
    logic bug = 1'b0;
    always_ff @(posedge clk) begin
        if (!op) saw_zero <= 1'b1;
        if (saw_zero && op) bug <= 1'b1;
    end
    always_comb assert (!bug);
endmodule
"#;
    let m = compile_sv("split_bug", sv);
    let spec = CaseSplitSpec {
        signal: "op".into(),
        values: vec![0, 1],
    };
    let res = run_case_split(&m, &spec, &PortfolioConfig::default()).expect("case split");
    assert!(
        matches!(res.outcome, ProveOutcome::Fail { .. }),
        "sound case-split MUST catch cross-cycle bug on time-varying input `op`, got {:?}",
        res.outcome
    );
}

#[test]
fn klive_and_l2s_catch_starvation_with_mutually_exclusive_fairness() {
    // Two mutually exclusive fairness constraints `fair(turn == 0)` and `fair(turn == 1)`
    // with an always-starving live property `done == 0`:
    // `run_klive` and `run_l2s` must NEVER falsely prove liveness!
    let mut m = Module::new("fair_starve");
    let clk = m.add_signal("clk", 1, false, SignalKind::Input);
    m.signal_mut(clk).is_clock = true;
    let turn = m.add_signal("turn", 1, false, SignalKind::Reg);
    m.signal_mut(turn).init = Some(ConstBits::zero(1));
    let e_turn = m.sig_expr(turn);
    let not_turn = m.logic_not(e_turn);
    m.ffs.push(Ff {
        signal: turn,
        next: not_turn,
        init: Some(ConstBits::zero(1)),
        clock: None,
        async_reset: None,
    });
    let one = m.c_bool(true);
    let zero = m.c_bool(false);
    m.properties.push(Property {
        name: "fair_0".into(),
        kind: PropertyKind::Fair,
        cond: not_turn,
        en: one,
        source: None,
    });
    m.properties.push(Property {
        name: "fair_1".into(),
        kind: PropertyKind::Fair,
        cond: e_turn,
        en: one,
        source: None,
    });
    m.properties.push(Property {
        name: "live_never_done".into(),
        kind: PropertyKind::Live,
        cond: zero,
        en: one,
        source: None,
    });

    let cfg = LiveConfig {
        depth: 6,
        solver: "z3".into(),
    };
    let kl = run_klive(&m, &cfg).expect("klive");
    assert!(
        matches!(kl, LiveOutcome::Fail { .. }),
        "klive MUST fail on always-starving design with alternating fairness, got {kl:?}"
    );
    let l2 = run_l2s(&m, &cfg).expect("l2s");
    assert!(
        matches!(l2, LiveOutcome::Fail { .. }),
        "l2s MUST fail on always-starving design with alternating fairness, got {l2:?}"
    );
}

#[test]
fn xcheck_div_by_zero_and_bit_accurate_shift() {
    // 1. `y = a / b` with 2-state inputs `a`, `b` MUST leak X when `b == 0`!
    let sv_div = r#"
module m_div_x(input logic [3:0] a, input logic [3:0] b, output logic [3:0] y);
    assign y = a / b;
endmodule
"#;
    let m_div = compile_sv("xcheck_div0", sv_div);
    let (_, res_div) = run_xcheck(&m_div, &XCheckConfig::default()).expect("xcheck div");
    assert!(
        matches!(res_div[0].status, XStatus::XLeak { .. }),
        "expected XLeak on division by zero, got {:?}",
        res_div[0].status
    );

    // 2. Shifting an uninitialized reg left by 2 leaves bit 0 cleanly 0 (X-free!), NOT all-X!
    let sv_sh = r#"
module m_shift_x(input logic clk, input logic [3:0] d, output logic lsb);
    logic [3:0] r;
    always_ff @(posedge clk) r <= d;
    wire [3:0] s = r << 2;
    assign lsb = s[0];
endmodule
"#;
    let m_sh = compile_sv("xcheck_shift", sv_sh);
    let (_, res_sh) = run_xcheck(&m_sh, &XCheckConfig::default()).expect("xcheck shift");
    assert!(
        matches!(res_sh[0].status, XStatus::XFree),
        "expected bit 0 of `(uninit_reg << 2)` to be XFree, got {:?}",
        res_sh[0].status
    );
}

#[test]
fn connectivity_cond_precedence_and_aiger_comb_mem() {
    // 1. Boolean precedence: `a || b && c` must parse as `a || (b && c)` (so `a=1, b=0, c=0` -> TRUE!).
    let mut m = Module::new("prec");
    let a = m.add_signal("a", 1, false, SignalKind::Input);
    let b = m.add_signal("b", 1, false, SignalKind::Input);
    let c = m.add_signal("c", 1, false, SignalKind::Input);
    let cond = parse_simple_cond(&mut m, "a || b && c").expect("parse");
    let ea = m.sig_expr(a);
    let eb = m.sig_expr(b);
    let ec = m.sig_expr(c);
    let nb = m.logic_not(eb);
    let nc = m.logic_not(ec);
    let guard = m.logic_and(ea, nb);
    let guard = m.logic_and(guard, nc);
    m.properties.push(Property {
        name: "prec_ok".into(),
        kind: PropertyKind::Assert,
        cond,
        en: guard,
        source: None,
    });
    let res = run_kinduction(&m, &ProveConfig::default()).expect("kind");
    assert!(
        matches!(res, ProveOutcome::Proved { .. }),
        "expected `a || b && c` with `a=1, b=0, c=0` to PROVE, got {res:?}"
    );

    // 2. AIGER bit-blaster + PDR must handle `comb_mem_writes` accurately!
    let mut cm = Module::new("comb_mem_pdr");
    let addr = cm.add_signal("addr", 2, false, SignalKind::Input);
    let data = cm.add_signal("data", 4, false, SignalKind::Input);
    let mem = cm.add_memory("lut", 2, 4, 4);
    let ea = cm.sig_expr(addr);
    let ed = cm.sig_expr(data);
    let one = cm.c_bool(true);
    cm.comb_mem_writes.push(vf_ir::MemWrite {
        mem,
        addr: ea,
        data: ed,
        enable: one,
        clock: None,
    });
    let rd = cm.intern(4, ExprKind::MemRead { mem, addr: ea });
    let eq = cm.eq(rd, ed, false);
    cm.properties.push(Property {
        name: "comb_mem_roundtrip".into(),
        kind: PropertyKind::Assert,
        cond: eq,
        en: one,
        source: None,
    });
    let pdr_res = run_pdr(&cm, &PdrConfig::default()).expect("pdr comb_mem");
    assert!(
        matches!(pdr_res, ProveOutcome::Proved { .. }),
        "expected AIGER/PDR to PROVE comb_mem_writes roundtrip, got {pdr_res:?}"
    );
}

#[test]
fn cli_verbose_debug_quiet_and_json_cleanliness() {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_veloformal");
    let sv = write_temp_sv(
        "verbose_demo",
        r#"
module verbose_demo(input logic clk, input logic rst);
    logic [3:0] cnt = 4'd0;
    always_ff @(posedge clk) begin
        if (rst) cnt <= 4'd0;
        else if (cnt < 4'd5) cnt <= cnt + 4'd1;
    end
    always_comb assert (cnt <= 4'd5);
endmodule
"#,
    );

    // 1. `-v` emits timestamped [elab], [kind], [done] progress to stderr while stdout stays clean.
    let out_v = Command::new(bin)
        .args(["prove", "-v", "--engine", "kind", sv.to_str().unwrap()])
        .output()
        .expect("run -v");
    assert!(out_v.status.success());
    let stdout_v = String::from_utf8_lossy(&out_v.stdout);
    let stderr_v = String::from_utf8_lossy(&out_v.stderr);
    assert!(stdout_v.contains("PROVED"), "stdout={stdout_v}");
    assert!(stderr_v.contains("[elab]"), "stderr={stderr_v}");
    assert!(stderr_v.contains("[kind]"), "stderr={stderr_v}");
    assert!(stderr_v.contains("[done]"), "stderr={stderr_v}");

    // 2. `-vv` emits [smt] solver diagnostics to stderr and keeps `--format json` stdout valid JSON!
    let out_vv = Command::new(bin)
        .args(["-vv", "inspect", "--format", "json", sv.to_str().unwrap()])
        .output()
        .expect("run -vv inspect");
    assert!(out_vv.status.success());
    let stdout_vv = String::from_utf8_lossy(&out_vv.stdout);
    let stderr_vv = String::from_utf8_lossy(&out_vv.stderr);
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout_vv).expect("stdout must remain valid JSON under -vv");
    assert_eq!(parsed["module_name"], "verbose_demo");
    assert!(stderr_vv.contains("[elab]"), "stderr={stderr_vv}");
    assert!(stderr_vv.contains("[prop]"), "stderr={stderr_vv}");

    // 3. `VF_VERBOSE=1` works via environment variable; `-q` keeps stderr silent.
    let out_env = Command::new(bin)
        .env("VF_VERBOSE", "1")
        .args(["bmc", "--depth", "3", sv.to_str().unwrap()])
        .output()
        .expect("run VF_VERBOSE=1");
    assert!(out_env.status.success());
    let stderr_env = String::from_utf8_lossy(&out_env.stderr);
    assert!(stderr_env.contains("[bmc]"), "stderr={stderr_env}");

    let out_q = Command::new(bin)
        .env("VF_VERBOSE", "1")
        .args(["-q", "bmc", "--depth", "3", sv.to_str().unwrap()])
        .output()
        .expect("run -q");
    assert!(out_q.status.success());
    let stderr_q = String::from_utf8_lossy(&out_q.stderr);
    assert!(stderr_q.trim().is_empty(), "expected silent stderr under -q, got: {stderr_q}");

    let _ = fs::remove_file(&sv);
}
