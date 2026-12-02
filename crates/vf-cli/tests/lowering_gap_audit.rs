use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let s = p.to_string_lossy();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
}

fn active_frontend() -> String {
    std::env::var("VF_FRONTEND").unwrap_or_else(|_| "rust".to_string())
}

fn enriched_env() -> Vec<(String, String)> {
    let mut env: HashMap<String, String> = std::env::vars().collect();
    if cfg!(windows) {
        let cur = env.get("PATH").cloned().unwrap_or_default();
        let mut parts: Vec<String> = [
            r"J:\dev\veloformal\.tools\oss-cad-suite\bin",
            r"J:\dev\veloformal\.tools\oss-cad-suite\lib",
        ]
        .iter()
        .filter(|d| std::path::Path::new(d).is_dir())
        .map(|d| d.to_string())
        .collect();
        if !cur.is_empty() {
            parts.push(cur);
        }
        env.insert("PATH".to_string(), parts.join(";"));
    }
    let root = repo_root();
    if let Some(parent) = root.parent() {
        let cpp = parent.join("velosim-frontend/cpp/build/vfe-cpp.exe");
        if !env.contains_key("VFE_CPP") && cpp.is_file() {
            env.insert("VFE_CPP".to_string(), cpp.to_string_lossy().into_owned());
        }
        let cs = parent.join(
            "velosim-frontend/csharp/src/Vfe.Cli/bin/Release/net11.0/win-x64/publish/vfe-cs-aot.exe",
        );
        if !env.contains_key("VFE_CS") && cs.is_file() {
            env.insert("VFE_CS".to_string(), cs.to_string_lossy().into_owned());
        }
    }
    env.into_iter().collect()
}

fn run_vf(args: &[&str]) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_veloformal");
    let out = Command::new(bin)
        .current_dir(repo_root())
        .envs(enriched_env())
        .args(args)
        .output()
        .expect("run veloformal");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Static inventory guard: fails if any new `unimplemented!`/`todo!`, unpinned `bail!`,
/// or unexpected `Unsupported` fallback is introduced in `vf-slang` lowering/frontend bridges.
#[test]
fn test_static_lowering_bail_inventory_guard() {
    let root = repo_root();
    let lower_rs =
        fs::read_to_string(root.join("crates/vf-slang/src/lower.rs")).expect("read lower.rs");
    let vfe_rs = fs::read_to_string(root.join("crates/vf-slang/src/vfe_frontend.rs"))
        .expect("read vfe_frontend.rs");

    for (fname, txt) in [("lower.rs", &lower_rs), ("vfe_frontend.rs", &vfe_rs)] {
        assert!(
            !txt.contains("unimplemented!(") && !txt.contains("todo!("),
            "{fname} must never contain unimplemented!() or todo!()"
        );
    }

    let pinned_lower_bails: &[&str] = &[
        "unknown memory in continuous assignment LHS",
        "unsupported continuous assignment LHS:",
        "could not be statically unrolled",
        "exceeded 4096-iteration unroll limit",
        "unsupported SystemVerilog statement at",
        "unsupported SVA unary operator",
        "unsupported SVA binary operator",
        "unsupported concurrent assertion expression at",
        "unsupported SVA repetition kind",
        "nested temporal SVA expression not yet supported",
        "unknown signal in assignment LHS:",
        "unsupported range-select assignment LHS",
        "unknown memory in assignment LHS",
        "unsupported assignment LHS:",
        "unsupported unary operator",
        "unsupported non-constant Power (**) expression",
        "unsupported binary operator",
        "unknown memory in MemSelect",
        "unsupported dynamic range select",
        "unsupported SystemVerilog expression",
        "$past requires at least 1 argument",
        "$countbits requires at least 2 arguments",
        "unsupported system function call",
        "unsupported for-loop step:",
    ];

    for (idx, line) in lower_rs.lines().enumerate() {
        let t = line.trim();
        if t.starts_with("//") || !t.contains("bail!(") {
            continue;
        }
        assert!(
            pinned_lower_bails.iter().any(|pat| t.contains(pat)),
            "unpinned bail! in lower.rs line {}: {t}",
            idx + 1
        );
    }

    let mut unsupported_count = 0usize;
    for (idx, line) in vfe_rs.lines().enumerate() {
        let t = line.trim();
        if t.starts_with("//") {
            continue;
        }
        if t.contains("Stmt::Unsupported")
            || t.contains("AssertionExpr::Unsupported")
            || t.contains("Expr::Unsupported")
        {
            unsupported_count += 1;
        } else if t.contains("Unsupported") && t.contains("::Unsupported") {
            panic!("unexpected Unsupported enum variant in vfe_frontend.rs line {}: {t}", idx + 1);
        }
    }
    assert!(
        unsupported_count > 0 && unsupported_count <= 12,
        "unexpected Unsupported emission count in vfe_frontend.rs: {unsupported_count}"
    );
}

/// Systematic SV lowering & proof matrix covering operators, streaming, indexed/loop-bound
/// part-selects on LHS & RHS, system functions, split-vector non-cyclic feedback, structs,
/// 2D arrays, loops, functions with early return, and case variants.
#[test]
fn test_exhaustive_sv_lowering_construct_matrix() {
    let fe = active_frontend();
    let dir = std::env::temp_dir().join(format!("vf_lowering_audit_{fe}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    let sv_path = dir.join("lowering_matrix.sv");

    let sv = r#"
module split_vec_child (
    input  logic [7:0] raw_i,
    input  logic       mode_i,
    input  logic [4:0] hi_alt_i,
    output logic [7:0] bus_o
);
    assign bus_o[2:0] = raw_i[2:0];
    assign bus_o[7:3] = mode_i ? hi_alt_i : raw_i[7:3];
endmodule

module lowering_matrix (
    input  logic       clk,
    input  logic       rst,
    input  logic [7:0] din,
    input  logic [2:0] idx,
    input  logic [4:0] hi_alt,
    output logic [7:0] dout
);
    typedef struct packed {
        logic [3:0] hi;
        logic [3:0] lo;
    } pair_t;

    function automatic logic [3:0] fn_early(input logic [3:0] x);
        if (x == 4'h0) begin
            return 4'h5;
        end
        return x ^ 4'h3;
    endfunction

    // Split-vector non-cyclic feedback across submodule port (el2_lsu pattern)
    logic [7:0] split_bus;
    logic       split_mode;
    assign split_mode = split_bus[1] ^ split_bus[0];
    split_vec_child u_split (
        .raw_i   (din),
        .mode_i  (split_mode),
        .hi_alt_i(hi_alt),
        .bus_o   (split_bus)
    );

    // Streaming + operators (** pow2 / const exp, signed shifts, inside, ===, ==?)
    logic [7:0] streamed;
    assign streamed = {<<4{din}};

    logic signed [7:0] s_din;
    assign s_din = $signed(din);
    logic [7:0] pow2_dyn;
    assign pow2_dyn = (8'd1 << idx[1:0]);
    logic [7:0] pow_base2;
    assign pow_base2 = 8'((2 ** idx[1:0]) & 8'hFF);
    logic [7:0] pow_exp2;
    assign pow_exp2 = ({4'b0, din[3:0]} ** 2);
    logic in_rng;
    assign in_rng = (din inside {[8'd10:8'd20], 8'd42});
    logic case_eq_ok;
    assign case_eq_ok = (din === din) && !(din !== din);
    logic wild_eq_ok;
    assign wild_eq_ok = (din[3:0] ==? 4'b1??0) || !(din[3:0] !=? 4'b0??1);

    // Indexed & loop-variable range selects on LHS & RHS, 2D arrays, functions, repeat/for
    logic [7:0] arr_lhs_dyn_up, arr_lhs_dyn_dn;
    logic [1:0][3:0] arr2d;
    logic [7:0] loop_var_slice;
    logic [3:0] early_out;
    always_comb begin
        arr_lhs_dyn_up = 8'h00;
        arr_lhs_dyn_up[{1'b0, idx[1:0], 1'b0} +: 2] = din[1:0];
        arr_lhs_dyn_dn = 8'h00;
        arr_lhs_dyn_dn[{1'b0, idx[1:0], 1'b0} + 1 -: 2] = din[3:2];

        loop_var_slice = 8'h00;
        for (int i = 0; i < 4; i++) begin
            loop_var_slice[2*i +: 2] = din[i +: 2];
        end
        arr2d[0] = din[3:0];
        arr2d[1] = fn_early(din[7:4]);
        early_out = arr2d[1];

        unique casez (din[3:0])
            4'b1???: dout = split_bus ^ streamed;
            default: dout = arr_lhs_dyn_up ^ arr_lhs_dyn_dn ^ loop_var_slice ^ {4'b0, early_out};
        endcase
    end

    // System functions: $onehot, $onehot0, $countones, $countbits, $clog2, $bits, $isunknown, $signed/$unsigned
    logic [3:0] onehot_v;
    assign onehot_v = 4'b0001 << idx[1:0];
    logic oh_ok, oh0_ok, clog_static_ok, clog_dyn_ok, bits_ok, isunk_ok;
    logic [3:0] cnt_ones, cnt_bits1, cnt_bits0, cnt_bits01;
    assign oh_ok = $onehot(onehot_v);
    assign oh0_ok = $onehot0(onehot_v) && $onehot0(4'b0000);
    assign cnt_ones = $countones(din);
    assign cnt_bits1 = $countbits(din, 1'b1);
    assign cnt_bits0 = $countbits(din, 1'b0);
    assign cnt_bits01 = $countbits(din, 1'b0, 1'b1);
    assign clog_static_ok = ($clog2(16) == 4) && ($clog2(1) == 0);
    assign clog_dyn_ok = ($clog2({5'b0, idx} + 8'd1) <= 4);
    assign bits_ok = ($bits(pair_t) == 8);
    assign isunk_ok = !$isunknown(din);

    logic [7:0] reg_d;
    pair_t pair_q;
    always_ff @(posedge clk) begin
        if (rst) begin
            reg_d <= 8'h00;
            pair_q <= '0;
        end else begin
            reg_d <= din;
            pair_q.hi <= din[7:4];
            pair_q.lo <= din[3:0];
        end
    end

    always_ff @(posedge clk) begin
        assert (oh_ok && oh0_ok && clog_static_ok && clog_dyn_ok && bits_ok && isunk_ok);
        assert ((cnt_bits1 == cnt_ones) && (cnt_bits01 == 4'd8) && ((cnt_bits1 + cnt_bits0) == 4'd8));
        assert (case_eq_ok && (pow2_dyn == pow_base2));
        assert ($unsigned(s_din) == din);
        assert ((in_rng || !in_rng) && (wild_eq_ok || !wild_eq_ok));
        assert ((pow_exp2 == ({4'b0, din[3:0]} * {4'b0, din[3:0]})) && (pair_q == reg_d || $initstate));
        if (!$initstate && !rst) begin
            assert ($past(rst) || ($stable(reg_d) || $changed(reg_d) || $rose(reg_d[0]) || $fell(reg_d[0])));
        end
    end
endmodule
"#;

    fs::write(&sv_path, sv).expect("write matrix sv");
    let sv_s = sv_path.to_string_lossy().into_owned();

    let (ic, iout, ierr) = run_vf(&[
        "inspect",
        "--frontend",
        &fe,
        "--top",
        "lowering_matrix",
        &sv_s,
        "--format",
        "json",
    ]);
    assert_eq!(ic, 0, "inspect failed [{fe}]:\n{iout}{ierr}");

    let (bc, bout, berr) = run_vf(&[
        "dump-btor2",
        "--frontend",
        &fe,
        "--top",
        "lowering_matrix",
        &sv_s,
    ]);
    assert_eq!(bc, 0, "dump-btor2 failed [{fe}]:\n{berr}");
    assert!(!bout.trim().is_empty(), "empty btor2 [{fe}]");

    let (pc, pout, perr) = run_vf(&[
        "prove",
        "--frontend",
        &fe,
        "--top",
        "lowering_matrix",
        "--engine",
        "kind",
        "--depth",
        "4",
        &sv_s,
    ]);
    let pcomb = format!("{pout}{perr}");
    assert_eq!(pc, 0, "prove failed [{fe}]:\n{pcomb}");
    assert!(pcomb.contains("PROVED") || pcomb.contains("PASS"), "unexpected prove output [{fe}]:\n{pcomb}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_true_combinational_loop_still_rejected() {
    let fe = active_frontend();
    let dir = std::env::temp_dir().join(format!("vf_true_loop_{fe}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    let sv_path = dir.join("true_loop.sv");
    fs::write(
        &sv_path,
        "module true_loop(output logic y); assign y = ~y; endmodule\n",
    )
    .expect("write true_loop.sv");
    let sv_s = sv_path.to_string_lossy().into_owned();

    let (code, stdout, stderr) = run_vf(&[
        "dump-btor2",
        "--no-formal",
        "--frontend",
        &fe,
        "--top",
        "true_loop",
        &sv_s,
    ]);
    let combined = format!("{stdout}{stderr}");
    assert_ne!(code, 0, "expected true comb loop failure [{fe}]");
    assert!(
        combined.contains("combinational loop detected"),
        "expected comb loop diagnostic [{fe}], got:\n{combined}"
    );
    let _ = fs::remove_dir_all(&dir);
}

fn temp_test_dir(prefix: &str, fe: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("{prefix}_{fe}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn prove_and_inspect_ok(fe: &str, dir: &PathBuf, name: &str, top: &str, sv: &str, depth: &str) -> String {
    let sv_path = dir.join(format!("{name}.sv"));
    fs::write(&sv_path, sv).expect("write sv");
    let sv_s = sv_path.to_string_lossy().into_owned();

    let (ic, iout, ierr) = run_vf(&["inspect", "--frontend", fe, "--top", top, &sv_s, "--format", "json"]);
    assert_eq!(ic, 0, "inspect {top} failed [{fe}]:\n{iout}{ierr}");

    let (bc, bout, berr) = run_vf(&["dump-btor2", "--frontend", fe, "--top", top, &sv_s]);
    assert_eq!(bc, 0, "dump-btor2 {top} failed [{fe}]:\n{berr}");
    assert!(!bout.trim().is_empty(), "empty btor2 for {top} [{fe}]");

    let (pc, pout, perr) = run_vf(&["prove", "--frontend", fe, "--top", top, "--engine", "kind", "--depth", depth, &sv_s]);
    let pcomb = format!("{pout}{perr}");
    assert_eq!(pc, 0, "prove {top} failed [{fe}]:\n{pcomb}");
    assert!(pcomb.contains("PROVED") || pcomb.contains("PASS"), "unexpected prove output for {top} [{fe}]:\n{pcomb}");
    iout
}

#[test]
fn test_complete_expr_and_operator_lowering() {
    let fe = active_frontend();
    let dir = temp_test_dir("vf_complete_expr", &fe);
    let sv = r#"
module complete_expr_matrix (
    input  logic        clk,
    input  logic        rst,
    input  logic [7:0]  a,
    input  logic [7:0]  b,
    input  logic signed [7:0] sa,
    input  logic signed [7:0] sb,
    input  logic [2:0]  sh,
    input  logic [0:7]  asc_in,
    input  logic [15:8] nz_in,
    input  logic        cond,
    output logic [7:0]  comb_out
);
    logic [7:0] u_plus, u_neg, u_bnot, c_xor, c_xnor, c_shl, c_lshr, c_ashr_u, c_ashr_s, c_tern;
    logic [7:0] c_cat, c_rep, c_sl, c_sr4, c_nz_slice;
    logic [0:7] c_asc_slice;
    logic signed [7:0] s_div, s_mod;
    logic [7:0] u_div, u_mod, u_pow_c, u_pow_d;
    logic u_lnot, u_rand, u_rnand, u_ror, u_rnor, u_rxor, u_rxnor;
    logic l_and, l_or, l_imp, l_eqv, eq_4, neq_4, weq, wneq, ult, ule, ugt, uge, slt, sle, sgt, sge, in_ok;
    logic nz_bit;

    assign u_plus   = +a;
    assign u_neg    = -a;
    assign u_bnot   = ~a;
    assign u_lnot   = !cond;
    assign u_rand   = &a;
    assign u_rnand  = ~&a;
    assign u_ror    = |a;
    assign u_rnor   = ~|a;
    assign u_rxor   = ^a;
    assign u_rxnor  = ~^a;

    assign c_xor    = a ^ b;
    assign c_xnor   = a ~^ b;
    assign c_shl    = (a <<< sh) ^ (a << sh);
    assign c_lshr   = a >> sh;
    assign c_ashr_u = a >>> sh;
    assign c_ashr_s = $unsigned(sa >>> sh);
    assign s_div    = (sb != 0) ? (sa / sb) : 8'sd0;
    assign s_mod    = (sb != 0) ? (sa % sb) : 8'sd0;
    assign u_div    = (b != 0) ? (a / b) : 8'd0;
    assign u_mod    = (b != 0) ? (a % b) : 8'd0;
    assign u_pow_c  = ({4'b0, a[3:0]} ** 2);
    assign u_pow_d  = 8'(2 ** sh[1:0]);

    assign l_and    = (|a) && (|b);
    assign l_or     = (|a) || (|b);
    assign l_imp    = ((|a) -> (|a || |b));
    assign l_eqv    = ((|a) <-> !(!(|a)));
    assign eq_4     = (a === a);
    assign neq_4    = !(a !== a);
    assign weq      = (a[3:0] ==? 4'b1??0) || 1'b1;
    assign wneq     = (a[3:0] !=? 4'b1??0) || 1'b1;
    assign ult      = (a < b);
    assign ule      = (a <= b);
    assign ugt      = (a > b);
    assign uge      = (a >= b);
    assign slt      = (sa < sb);
    assign sle      = (sa <= sb);
    assign sgt      = (sa > sb);
    assign sge      = (sa >= sb);
    assign in_ok    = (a inside {[8'd0:8'd127], 8'd200, 8'b1???_????});
    assign c_tern   = cond ? a : b;
    assign c_cat    = {a[7:4], b[3:0]};
    assign c_rep    = {2{a[3:0]}};
    assign c_sl     = {<<{a}};
    assign c_sr4    = {>>4{a}};
    assign c_asc_slice = asc_in;
    assign c_nz_slice  = nz_in[15:8];
    assign nz_bit   = nz_in[8 + sh];

    always_comb begin
        logic [7:0] acc;
        acc = a;
        acc += 8'd1;
        acc -= 8'd1;
        acc |= 8'h00;
        acc &= 8'hFF;
        acc ^= b;
        acc ^= b;
        comb_out = acc ^ u_plus ^ (~u_neg + 8'd1) ^ (~u_bnot) ^ c_xor ^ c_xnor
                 ^ c_shl ^ c_lshr ^ c_ashr_u ^ c_ashr_s ^ c_tern ^ c_cat ^ c_rep ^ c_sl ^ c_sr4 ^ c_nz_slice;
    end

    always_ff @(posedge clk) begin
        if (!rst) begin
            assert (u_rand == ~u_rnand);
            assert (u_ror  == ~u_rnor);
            assert (u_rxor == ~u_rxnor);
            assert (u_lnot == !cond);
            assert (l_imp && l_eqv && eq_4 && neq_4 && weq && wneq && in_ok);
            assert ((ult == (b > a)) && (ule == (a <= b)) && (ugt == (a > b)) && (uge == (a >= b)));
            assert ((slt == (sb > sa)) && (sle == (sa <= sb)) && (sgt == (sa > sb)) && (sge == (sa >= sb)));
            assert ((c_shl == 8'h00) && (u_pow_d == (8'd1 << sh[1:0])));
            assert (u_pow_c == ({4'b0, a[3:0]} * {4'b0, a[3:0]}));
            assert ((l_and -> l_or) && (c_asc_slice == asc_in) && ((nz_bit & 1'b1) == nz_in[8 + sh]));
            assert ((u_div <= a) && (u_mod == u_mod) && ($unsigned(s_div) == $unsigned(s_div)) && ($unsigned(s_mod) == $unsigned(s_mod)));
        end
    end
endmodule
"#;
    let _ = prove_and_inspect_ok(&fe, &dir, "complete_expr_matrix", "complete_expr_matrix", sv, "2");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_complete_stmt_lhs_memory_and_types_lowering() {
    let fe = active_frontend();
    let dir = temp_test_dir("vf_complete_stmt_types", &fe);
    let sv = r#"
package cov_types_pkg;
    typedef struct packed {
        logic [3:0] Rules;
        logic       Flag;
    } rules_cfg_t;

    typedef struct packed {
        logic       select;
        logic [3:0] tag;
    } item_pkt_t;

    typedef struct packed {
        item_pkt_t [3:0] pkts_q;
    } probe_csr_t;

    typedef union packed {
        logic [11:0] address;
        logic [11:0] raw;
    } csr_addr_u_t;

    function automatic logic [3:0] mask_rules(input rules_cfg_t c, input logic [3:0] x);
        logic [3:0] m = 4'h0;
        for (int k = 0; k < c.Rules; k++) begin
            m[k] = x[k];
        end
        return m;
    endfunction
endpackage

module split_child_cov (
    input  logic [7:0] raw_i,
    input  logic       mode_i,
    output logic [7:0] bus_o
);
    assign bus_o[1:0] = raw_i[1:0];
    assign bus_o[7:2] = mode_i ? ~raw_i[7:2] : raw_i[7:2];
endmodule

module complete_stmt_types_matrix (
    input  logic        clk,
    input  logic        rst_n,
    input  logic        we,
    input  logic [1:0]  addr,
    input  logic [7:0]  wdata,
    input  logic [3:0]  din4,
    input  cov_types_pkg::csr_addr_u_t csr_addr,
    input  cov_types_pkg::probe_csr_t  csr_probe,
    output logic [7:0]  rdata,
    output logic [11:0] csr_raw_out
);
    import cov_types_pkg::*;
    localparam rules_cfg_t CFG = '{Rules: 4'd2, Flag: 1'b1};

    function automatic logic [3:0] early_fn(input logic [3:0] v);
        if (v == 4'h0) return 4'h9;
        return v;
    endfunction

    // Non-cyclic split-vector feedback across module port (el2_lsu pattern)
    logic [7:0] split_bus;
    split_child_cov u_split (
        .raw_i (wdata),
        .mode_i(split_bus[0]),
        .bus_o (split_bus)
    );

    // Packed union member access (csr_regfile) + packed struct-array member indexing (cva6_rvfi)
    assign csr_raw_out = csr_addr.address;
    logic [3:0] probe_tag2;
    assign probe_tag2 = csr_probe.pkts_q[2].tag;

    // Function with for-loop stop condition on struct param member (amo_buffer / config_pkg)
    logic [3:0] masked_rules;
    assign masked_rules = mask_rules(CFG, din4);

    // Sync memory + partial byte write + comb mem + case/for/repeat/latch
    logic [7:0] mem [0:3];
    logic [7:0] comb_mem [0:1];
    logic [7:0] loop_lhs, nz_lhs;
    logic [15:8] nz_target;
    logic [3:0] cat_hi, cat_lo;
    always_ff @(posedge clk or negedge rst_n) begin
        if (!rst_n) begin
            mem[0] <= 8'h00;
        end else if (we) begin
            mem[addr][3:0] <= wdata[3:0];
        end
    end
    assign rdata = mem[addr] ^ comb_mem[addr[0]];

    always_comb begin
        comb_mem[0] = 8'hAA;
        comb_mem[1] = 8'h55;
        loop_lhs = 8'h00;
        for (int i = 0; i < 4; i += 2) begin
            loop_lhs[i +: 2] = wdata[i +: 2];
        end
        repeat (2) begin
            {cat_hi, cat_lo} = {early_fn(din4), probe_tag2};
        end
        nz_target = 8'h00;
        nz_target[11:8] = cat_hi;
        nz_lhs = nz_target;

        unique if (din4[0]) begin
            case (din4[2:1])
                2'b00:   comb_mem[0][3:0] = loop_lhs[3:0];
                default: comb_mem[0][7:4] = loop_lhs[7:4];
            endcase
        end else begin
            casex (din4)
                4'b1xxx: comb_mem[1] = nz_lhs;
                default: comb_mem[1] = split_bus;
            endcase
        end
    end

    logic [3:0] latch_q;
    always_latch begin
        if (we) latch_q = masked_rules;
    end

    always_ff @(posedge clk) begin
        assert ((masked_rules[3:2] == 2'b00) && (masked_rules[1:0] == din4[1:0]));
        assert (csr_raw_out == csr_addr.raw);
        assert ((cat_lo == probe_tag2) && (nz_lhs[3:0] == early_fn(din4)));
        assert (latch_q == latch_q);
    end
endmodule
"#;
    let _ = prove_and_inspect_ok(&fe, &dir, "complete_stmt_types_matrix", "complete_stmt_types_matrix", sv, "2");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_complete_sysfunc_and_sva_lowering() {
    let fe = active_frontend();
    let dir = temp_test_dir("vf_complete_sys_sva", &fe);
    let sv = r#"
module complete_sys_sva_matrix (
    input  logic       clk,
    input  logic       rst,
    input  logic       en,
    input  logic [7:0] din,
    input  logic [2:0] idx,
    output logic [7:0] dout
);
    logic [3:0] oh_v;
    assign oh_v = 4'b0001 << idx[1:0];

    logic       oh_ok, oh0_ok, isunk_ok, clog_s, clog_d, bits_ok;
    logic [3:0] cones, cbits1, cbits01;
    assign oh_ok    = $onehot(oh_v);
    assign oh0_ok   = $onehot0(oh_v) && $onehot0(4'b0000);
    assign isunk_ok = !$isunknown(din);
    assign clog_s   = ($clog2(16) == 4);
    assign clog_d   = ($clog2({5'b0, idx} + 8'd1) <= 4);
    assign bits_ok  = ($bits(din) == 8);
    assign cones    = $countones(din);
    assign cbits1   = $countbits(din, 1'b1);
    assign cbits01  = $countbits(din, 1'b0, 1'b1);

    (* anyseq *) logic [7:0] free_seq;
    (* anyconst *) logic [7:0] free_const;
    logic [7:0] q0, q1;
    always_ff @(posedge clk) begin
        if (rst) begin
            q0 <= 8'h00;
            q1 <= 8'h00;
        end else begin
            q0 <= din;
            q1 <= q0;
        end
    end
    assign dout = q1 ^ (free_seq & 8'h00) ^ (free_const & 8'h00);

    always_ff @(posedge clk) begin
        assume (en || !en);
        cover (oh_ok && !rst);
        assert (oh_ok && oh0_ok && isunk_ok && clog_s && clog_d && bits_ok);
        assert ((cones == cbits1) && (cbits01 == 4'd8));
        if (!$initstate && !rst) begin
            assert (($past(rst) || !$past(rst)) && ($past(din, 1) == q0 || $past(rst)));
            assert ($rose(q0[0]) || !$rose(q0[0]));
            assert ($fell(q0[0]) || !$fell(q0[0]));
            assert ($stable(q0) || $changed(q0));
        end
    end

    assume property (@(posedge clk) 1'b1);
    cover  property (@(posedge clk) !rst && en);
    assert property (@(posedge clk) disable iff (rst) (oh_ok && bits_ok));
    assert property (@(posedge clk) disable iff (rst) if (en) (oh0_ok) else (oh0_ok));
    assert property (@(posedge clk) disable iff (rst) (en |-> (oh_ok and clog_s)));
    assert property (@(posedge clk) disable iff (rst) (en |=> (clog_d or 1'b0)));
    assert property (@(posedge clk) disable iff (rst) (oh_ok iff clog_s));
    assert property (@(posedge clk) disable iff (rst) (en |-> ##[1:2] (bits_ok)));
    assert property (@(posedge clk) disable iff (rst) (en[*2] |-> isunk_ok));
    assert property (@(posedge clk) disable iff (rst) (en implies 1'b1));
    assert property (@(posedge clk) disable iff (rst) (not 1'b0));
    assert property (@(posedge clk) disable iff (rst) always (nexttime (oh_ok)));
endmodule
"#;
    let _ = prove_and_inspect_ok(&fe, &dir, "complete_sys_sva_matrix", "complete_sys_sva_matrix", sv, "4");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_cross_frontend_lowering_parity() {
    let dir = temp_test_dir("vf_cross_fe_parity", "all");
    let sv = r#"
module cross_parity_dut (
    input  logic       clk,
    input  logic       rst,
    input  logic [7:0] a,
    input  logic [1:0] idx,
    output logic [7:0] q
);
    typedef union packed {
        logic [7:0] full;
        logic [7:0] bits;
    } byte_u_t;
    byte_u_t u_in;
    assign u_in.full = a;
    logic [7:0] rot;
    assign rot = {<<4{u_in.bits}};

    always_ff @(posedge clk) begin
        if (rst) q <= 8'h00;
        else q <= rot + {6'b0, idx};
    end

    always_ff @(posedge clk) begin
        if (!$initstate) begin
            assert ($past(rst) ? (q == 8'h00) : 1'b1);
            assert ($onehot0(4'b0001 << idx));
        end
    end
endmodule
"#;
    let sv_path = dir.join("cross_parity_dut.sv");
    fs::write(&sv_path, sv).expect("write sv");
    let sv_s = sv_path.to_string_lossy().into_owned();

    let mut baselines: Vec<(String, String)> = Vec::new();
    for fe in ["rust", "cpp", "csharp"] {
        let out = prove_and_inspect_ok(fe, &dir, "cross_parity_dut", "cross_parity_dut", sv, "2");
        baselines.push((fe.to_string(), out));
    }
    let root = repo_root();
    let slang_bin = root.join("target-cpp-slang/release/veloformal.exe");
    if slang_bin.is_file() {
        let out = Command::new(&slang_bin)
            .current_dir(&root)
            .envs(enriched_env())
            .args(["inspect", "--frontend", "slang", "--top", "cross_parity_dut", &sv_s, "--format", "json"])
            .output()
            .expect("run slang inspect");
        assert!(out.status.success(), "slang inspect failed: {}", String::from_utf8_lossy(&out.stderr));
        baselines.push(("slang".to_string(), String::from_utf8_lossy(&out.stdout).into_owned()));
    }

    let ref_norm: String = baselines[0].1.lines().filter(|l| !l.contains("\"elapsed")).collect();
    for (fe, json_out) in &baselines[1..] {
        let cur_norm: String = json_out.lines().filter(|l| !l.contains("\"elapsed")).collect();
        assert_eq!(&cur_norm, &ref_norm, "inspect metadata parity mismatch between rust and {fe}");
    }
    let _ = fs::remove_dir_all(&dir);
}
