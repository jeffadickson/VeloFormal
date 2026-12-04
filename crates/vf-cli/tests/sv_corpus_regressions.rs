use std::path::PathBuf;
use std::process::Command;

fn vf_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_veloformal"))
}

fn write_temp_sv(name: &str, content: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("vf_sv_corpus_regressions");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    path
}

#[test]
fn test_slang_elaboration_reports_diagnostics_on_missing_module() {
    let sv = write_temp_sv(
        "missing_sub.sv",
        r#"
module top_missing (input logic a, output logic b);
    nonexistent_sub u_sub (.x(a), .y(b));
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["inspect", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("nonexistent_sub"),
        "expected Slang diagnostic mentioning 'nonexistent_sub', got: {stderr}"
    );
    assert!(
        !stderr.contains("(no diagnostics)"),
        "diagnostics should not be dropped: {stderr}"
    );
}

#[test]
fn test_block_local_var_decl_in_always_comb() {
    let sv = write_temp_sv(
        "block_local_var.sv",
        r#"
module block_local_var (
    input  logic [3:0] a,
    input  logic       sel,
    output logic [3:0] y
);
    always_comb begin
        automatic logic [3:0] tmp = a ^ 4'h5;
        if (sel) begin
            tmp = a + 4'd1;
        end
        y = tmp;
    end

    always_comb begin
        if (sel)
            assert(y == (a + 4'd1));
        else
            assert(y == (a ^ 4'h5));
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got status={:?} stdout={stdout} stderr={stderr}",
        out.status
    );
}

#[test]
fn test_power_operator_lowering_and_proof() {
    let sv = write_temp_sv(
        "power_op.sv",
        r#"
module power_op (
    input  logic [2:0] sh,
    input  logic [3:0] x,
    output logic [7:0] pow2,
    output logic [7:0] cube
);
    assign pow2 = 8'd2 ** sh;
    assign cube = x ** 4'd3;

    always_comb begin
        assert(pow2 == (8'd1 << sh));
        assert(cube == (x * x * x));
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got status={:?} stdout={stdout} stderr={stderr}",
        out.status
    );
}

#[test]
fn test_inspect_hierarchical_clock_and_rst_ni_detection() {
    let sv = write_temp_sv(
        "hier_clk_rst.sv",
        r#"
module leaf_reg (
    input  logic clk_i,
    input  logic rst_ni,
    input  logic d_i,
    output logic q_o
);
    always_ff @(posedge clk_i or negedge rst_ni) begin
        if (!rst_ni) q_o <= 1'b0;
        else q_o <= d_i;
    end
endmodule

module top_hier (
    input  logic clk_i,
    input  logic rst_ni,
    input  logic d_i,
    output logic q_o
);
    leaf_reg u_leaf (
        .clk_i  (clk_i),
        .rst_ni (rst_ni),
        .d_i    (d_i),
        .q_o    (q_o)
    );
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["inspect", "--top", "top_hier", sv.to_str().unwrap(), "--format", "json"])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "inspect failed: stdout={stdout} stderr={stderr}"
    );
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid json");
    assert_eq!(v["clocks"], serde_json::json!(["clk_i"]));
    assert_eq!(v["reset"]["name"], "rst_ni");
    assert_eq!(v["reset"]["active_low"], true);
}

#[test]
fn test_comb_unpacked_array_bit_and_range_assigns() {
    let sv = write_temp_sv(
        "comb_unpacked_arr.sv",
        r#"
module comb_unpacked_arr (
    input  logic [3:0] in_v,
    output logic [1:0] out_v
);
    wire [1:0] stage [0:1];
    assign stage[0][0] = in_v[0] | in_v[1];
    assign stage[0][1] = in_v[2] | in_v[3];
    assign stage[1][1:0] = stage[0];
    assign out_v = stage[1];

    always_comb begin
        assert(out_v[0] == (in_v[0] | in_v[1]));
        assert(out_v[1] == (in_v[2] | in_v[3]));
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_zero_count_replication_in_concat_no_panic() {
    let sv = write_temp_sv(
        "zero_rep_concat.sv",
        r#"
module zero_rep_concat #(
    parameter int WIDTH = 4,
    parameter int W = 4
) (
    input  logic [WIDTH-1:0] a,
    output logic [W-1:0]     y
);
    assign y = {{W-WIDTH{1'b0}}, a};

    always_comb begin
        assert(y == a);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_dead_ternary_oob_range_select_no_panic() {
    let sv = write_temp_sv(
        "dead_oob_slice.sv",
        r#"
module dead_oob_slice #(
    parameter int ID_ENABLE = 0
) (
    input  logic [9:0] bus,
    output logic [7:0] id_out
);
    assign id_out = ID_ENABLE ? bus[9 +: 8] : 8'd0;

    always_comb begin
        assert(id_out == 8'd0);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_comb_scratch_var_no_false_comb_loop() {
    let sv = write_temp_sv(
        "comb_scratch_var.sv",
        r#"
module comb_scratch_var (
    input  logic       en,
    input  logic [3:0] a,
    output logic [3:0] y
);
    integer tmp;
    always @* begin
        y = 4'd0;
        if (en) begin
            tmp = a + 4'd1;
            y = tmp[3:0];
        end
    end

    always_comb begin
        if (en)
            assert(y == (a + 4'd1));
        else
            assert(y == 4'd0);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_initial_block_if_statement_lowers_init_value() {
    let sv = write_temp_sv(
        "init_if.sv",
        r#"
module init_if #(parameter bit OPT_INITIAL = 1'b1) (
    input  logic i_clk,
    input  logic i_reset,
    output logic valid_o
);
    logic f_past_valid;
    initial f_past_valid = 1'b0;
    always @(posedge i_clk) f_past_valid <= 1'b1;

    initial if (OPT_INITIAL) valid_o = 1'b0;
    always @(posedge i_clk) begin
        if (i_reset) valid_o <= 1'b0;
        else valid_o <= 1'b1;
    end

    always @(posedge i_clk) begin
        if (!f_past_valid)
            assert(!valid_o);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_byte_enable_mem_partial_slice_write_proves() {
    let sv = write_temp_sv(
        "byte_en_mem.sv",
        r#"
module byte_en_mem (
    input  logic        i_clk,
    input  logic        i_reset,
    input  logic        we,
    input  logic [3:0]  addr,
    input  logic [3:0]  wstrb,
    input  logic [31:0] wdata
);
    reg [31:0] mem [0:15];
    (* anyconst *) reg [3:0] f_addr;
    reg [31:0] f_data;
    reg f_past_valid;
    integer ik;

    initial f_past_valid = 1'b0;
    always @(posedge i_clk) f_past_valid <= 1'b1;

    always @(*) begin
        if (!f_past_valid)
            assume(i_reset);
        if (i_reset)
            assume(mem[f_addr] == f_data);
    end

    initial f_data = 32'd0;
    always @(posedge i_clk) begin
        if (!i_reset && we) begin
            for (ik = 0; ik < 4; ik = ik + 1) begin
                if (wstrb[ik])
                    mem[addr][8*ik +: 8] <= wdata[8*ik +: 8];
            end
        end
    end

    always @(posedge i_clk) begin
        if (!i_reset && we && addr == f_addr) begin
            for (ik = 0; ik < 4; ik = ik + 1) begin
                if (wstrb[ik])
                    f_data[8*ik +: 8] <= wdata[8*ik +: 8];
            end
        end
    end

    always @(*) begin
        assert(mem[f_addr] == f_data);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_inspect_detects_i_reset_active_high() {
    let sv = write_temp_sv(
        "i_reset_detect.sv",
        r#"
module i_reset_detect (
    input  logic i_clk,
    input  logic i_reset,
    input  logic d,
    output logic q
);
    always_ff @(posedge i_clk) begin
        if (i_reset) q <= 1'b0;
        else q <= d;
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["inspect", sv.to_str().unwrap(), "--format", "json"])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "inspect failed: stdout={stdout} stderr={stderr}"
    );
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid json");
    assert_eq!(v["reset"]["name"], "i_reset");
    assert_eq!(v["reset"]["active_low"], false);
}

#[test]
fn test_isunknown_sysfunc_lowers_to_false_in_two_state() {
    let sv = write_temp_sv(
        "isunknown_check.sv",
        r#"
module isunknown_check (
    input  logic [7:0] a,
    output logic [7:0] y
);
    assign y = a + 8'd1;
    always_comb begin
        assert(!$isunknown(y));
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_local_var_range_and_bit_slice_writes() {
    let sv = write_temp_sv(
        "local_slice_write.sv",
        r#"
module local_slice_write (
    input  logic [3:0] hi,
    input  logic [3:0] lo,
    output logic [7:0] y
);
    always_comb begin
        automatic logic [7:0] tmp;
        tmp[7:4] = hi;
        tmp[3:0] = lo;
        tmp[0] = 1'b1;
        y = tmp;
    end
    always_comb begin
        assert(y == {hi, lo[3:1], 1'b1});
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_2d_packed_array_procedural_bit_select_write() {
    let sv = write_temp_sv(
        "packed_2d_proc.sv",
        r#"
module packed_2d_proc (
    input  logic a,
    input  logic b,
    output logic [1:0][1:0] grid
);
    always_comb begin
        grid = '0;
        grid[0][1] = a;
        grid[1][0] = b;
    end
    always_comb begin
        assert(grid[0][1] == a);
        assert(grid[1][0] == b);
        assert(grid[0][0] == 1'b0);
        assert(grid[1][1] == 1'b0);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_clog2_and_bits_sysfuncs_prove() {
    let sv = write_temp_sv(
        "clog2_bits.sv",
        r#"
module clog2_bits #(parameter int STRB_WIDTH = 4) (
    input  logic [3:0] x,
    output logic [3:0] c_const,
    output logic [3:0] c_dyn,
    output logic [7:0] w_bits
);
    always_comb begin
        c_const = $clog2(STRB_WIDTH);
        c_dyn   = $clog2(x);
        w_bits  = $bits(x);
    end
    always_comb begin
        assert(c_const == 4'd2);
        assert(w_bits == 8'd4);
        if (x == 4'd0 || x == 4'd1) assert(c_dyn == 4'd0);
        else if (x == 4'd2) assert(c_dyn == 4'd1);
        else if (x <= 4'd4) assert(c_dyn == 4'd2);
        else if (x <= 4'd8) assert(c_dyn == 4'd3);
        else assert(c_dyn == 4'd4);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_const_func_call_and_lut_and_sysfunc_low_high_fold() {
    let sv = write_temp_sv(
        "const_fold_lut_func.sv",
        r#"
module const_fold_lut_func (
    input  logic [3:0] a,
    output logic [3:0] y
);
    localparam logic [3:0] LUT [0:3] = '{4'h1, 4'h3, 4'h5, 4'h7};

    function automatic logic [3:0] mask_fn(input int idx);
        logic [3:0] tmp [0:1];
        tmp[0] = LUT[idx];
        tmp[1] = 4'h2;
        return tmp[0] ^ tmp[1];
    endfunction

    wire [3:0] k = mask_fn(2);
    wire [3:0] lo_val = $low(a);
    assign y = a ^ k ^ lo_val;

    always_comb begin
        assert(k == (4'h5 ^ 4'h2));
        assert(lo_val == 4'd0);
        assert(y == (a ^ 4'h7));
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_oob_static_bit_select_in_dead_branch_no_panic() {
    let sv = write_temp_sv(
        "oob_bit_sel.sv",
        r#"
module oob_bit_sel #(parameter bit EN = 1'b0) (
    input  logic [0:0] a,
    output logic y
);
    assign y = EN ? a[1] : a[0];
    always_comb begin
        assert(y == a[0]);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_bit_by_bit_muxed_comb_loop_no_false_cycle() {
    let sv = write_temp_sv(
        "bit_by_bit_mux.sv",
        r#"
module bit_by_bit_mux (
    input  logic [3:0] sel,
    input  logic [3:0] d,
    output logic [3:0] err
);
    integer i;
    always @* begin
        for (i = 0; i < 4; i = i + 1) begin
            if (sel[i]) begin
                err[i] = d[i];
            end else begin
                err[i] = 1'b0;
            end
        end
    end
    always_comb begin
        assert(err == (sel & d));
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_inspect_detects_resetn_active_low() {
    let sv = write_temp_sv(
        "resetn_detect.sv",
        r#"
module resetn_detect (
    input  logic clk,
    input  logic resetn,
    input  logic d,
    output logic q
);
    always_ff @(posedge clk) begin
        if (!resetn) q <= 1'b0;
        else q <= d;
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["inspect", sv.to_str().unwrap(), "--format", "json"])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "inspect failed: {stdout} {stderr}");
    let v: serde_json::Value = serde_json::from_str(&stdout).expect("valid json");
    assert_eq!(v["reset"]["name"], "resetn");
    assert_eq!(v["reset"]["active_low"], true);
}

#[test]
fn test_disjoint_2d_packed_round_chain_no_false_cycle() {
    let sv = write_temp_sv(
        "packed_round_chain.sv",
        r#"
module packed_round_chain (
    input  logic [7:0] data_i,
    input  logic [7:0] key_i,
    output logic [7:0] data_o
);
    logic [3:0][7:0] state;
    assign state[0] = data_i;

    for (genvar k = 1; k <= 3; k++) begin : gen_round
        logic [7:0] xored;
        assign xored = state[k-1] ^ key_i;
        always_comb begin
            // Bit-level permutation + slice write into disjoint round slot
            automatic logic [7:0] tmp;
            for (int b = 0; b < 8; b++) begin
                tmp[b] = xored[(b + 1) % 8];
            end
            state[k] = tmp;
        end
    end

    assign data_o = state[3];

    always_comb begin
        // 3 rounds of (XOR key_i then rotate-right-1)
        automatic logic [7:0] x1, r1, x2, r2, x3, r3;
        x1 = data_i ^ key_i;
        r1 = { x1[0], x1[7:1] };
        x2 = r1 ^ key_i;
        r2 = { x2[0], x2[7:1] };
        x3 = r2 ^ key_i;
        r3 = { x3[0], x3[7:1] };
        assert(data_o == r3);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_2d_localparam_const_array_static_and_dynamic_lookup() {
    let sv = write_temp_sv(
        "const_array_2d.sv",
        r#"
module const_array_2d (
    input  logic [1:0] rnd,
    output logic [7:0] sum_o,
    output logic [7:0] rc_o
);
    localparam int MAT [2][2] = '{ '{1, 2}, '{3, 4} };
    localparam logic [7:0] RC [4] = '{ 8'h11, 8'h22, 8'h33, 8'h44 };

    always_comb begin
        automatic logic [7:0] acc = 8'd0;
        for (int x = 0; x < 2; x++) begin
            for (int y = 0; y < 2; y++) begin
                acc = acc + MAT[x][y][7:0];
            end
        end
        sum_o = acc;
        rc_o  = RC[rnd];
    end

    always_comb begin
        assert(sum_o == 8'd10);
        if (rnd == 2'd0) assert(rc_o == 8'h11);
        else if (rnd == 2'd1) assert(rc_o == 8'h22);
        else if (rnd == 2'd2) assert(rc_o == 8'h33);
        else assert(rc_o == 8'h44);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_local_exprs_indirect_bit_select_write_in_func() {
    let sv = write_temp_sv(
        "local_indirect_bit.sv",
        r#"
module local_indirect_bit (
    input  logic [3:0] in_v,
    output logic [3:0] out_v
);
    localparam logic [3:0][1:0] PERM = { 2'd0, 2'd1, 2'd2, 2'd3 };

    function automatic logic [3:0] perm4(logic [3:0] s, logic [3:0][1:0] p);
        logic [3:0] res;
        res = 4'd0;
        for (int k = 0; k < 4; k++) begin
            res[p[k]] = s[k];
        end
        return res;
    endfunction

    assign out_v = perm4(in_v, PERM);

    always_comb begin
        assert(out_v == {in_v[0], in_v[1], in_v[2], in_v[3]});
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_sv_torture_gauntlet_single_file_proves_unbounded() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/sv_torture_gauntlet.sv");
    let f = fixture.to_str().unwrap();

    // 1. inspect: hierarchical clock & rst_ni detection
    let insp = Command::new(vf_bin())
        .args(["inspect", "--top", "sv_torture_gauntlet", f, "--format", "json"])
        .output()
        .expect("run inspect");
    assert!(insp.status.success(), "inspect failed: {}", String::from_utf8_lossy(&insp.stderr));
    let v: serde_json::Value = serde_json::from_slice(&insp.stdout).expect("valid json");
    assert_eq!(v["clocks"], serde_json::json!(["clk_i"]));
    assert_eq!(v["reset"]["name"], "rst_ni");
    assert_eq!(v["reset"]["active_low"], true);

    // 2. prove: unbounded proof of all assertions (including ==?, **, >>>, $clog2, LUTs, RAM, round chain)
    let prv = Command::new(vf_bin())
        .args(["prove", "--top", "sv_torture_gauntlet", f])
        .output()
        .expect("run prove");
    let stdout = String::from_utf8_lossy(&prv.stdout);
    let stderr = String::from_utf8_lossy(&prv.stderr);
    assert!(
        prv.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );

    // 3. dump-btor2 & dump-smt2
    let btor = Command::new(vf_bin())
        .args(["dump-btor2", "--top", "sv_torture_gauntlet", f])
        .output()
        .expect("run dump-btor2");
    assert!(btor.status.success(), "dump-btor2 failed");
    let smt = Command::new(vf_bin())
        .args(["dump-smt2", "--top", "sv_torture_gauntlet", f])
        .output()
        .expect("run dump-smt2");
    assert!(smt.status.success(), "dump-smt2 failed");
}

#[test]
fn test_dynamic_indexed_part_select_lhs_write_proves() {
    let sv = write_temp_sv(
        "dyn_part_select_lhs.sv",
        r#"
module dyn_part_select_lhs (
    input  logic [1:0]  byte_idx,
    input  logic [7:0]  byte_val,
    input  logic [31:0] base_val,
    output logic [31:0] up_o,
    output logic [31:0] down_o
);
    always_comb begin
        up_o = base_val;
        up_o[8*byte_idx +: 8] = byte_val;

        down_o = base_val;
        down_o[8*byte_idx + 7 -: 8] = byte_val;
    end

    always_comb begin
        assert(up_o == down_o);
        assert(up_o[8*byte_idx +: 8] == byte_val);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_multi_write_shift_reg_mem_smt2_no_exponential_blowup() {
    // Models SHA-256 W-memory style shift register: 32 conditional writes to one
    // unpacked array in a single always block. Previously caused O(2^32) SMT2 blowup.
    let sv = write_temp_sv(
        "multi_write_mem.sv",
        r#"
module multi_write_mem (
    input  logic        clk,
    input  logic        rst_n,
    input  logic        shift_en,
    input  logic [7:0]  in_val,
    output logic [7:0]  head_o
);
    logic [7:0] mem [0:31];
    integer i;

    always @(posedge clk or negedge rst_n) begin
        if (!rst_n) begin
            for (i = 0; i < 32; i = i + 1)
                mem[i] <= 8'h00;
        end else if (shift_en) begin
            for (i = 0; i < 31; i = i + 1)
                mem[i] <= mem[i + 1];
            mem[31] <= in_val;
        end
    end

    assign head_o = mem[0];

    always @(posedge clk) begin
        if (rst_n) begin
            assert(head_o == mem[0]);
        end
    end
endmodule
"#,
    );

    // 1. dump-smt2 must finish rapidly and produce linear-size output (not 2^32)
    let smt = Command::new(vf_bin())
        .args(["dump-smt2", sv.to_str().unwrap()])
        .output()
        .expect("run dump-smt2");
    assert!(
        smt.status.success(),
        "dump-smt2 failed: {}",
        String::from_utf8_lossy(&smt.stderr)
    );
    let smt_out = String::from_utf8_lossy(&smt.stdout);
    assert!(
        smt_out.contains("(define-fun m0_w0_s1"),
        "expected named define-fun for memory write step"
    );
    assert!(
        smt_out.len() < 200_000,
        "SMT2 output unexpectedly large ({} bytes)",
        smt_out.len()
    );

    // 2. prove must succeed with Z3 accepting the define-fun array bindings
    let prv = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run prove");
    let stdout = String::from_utf8_lossy(&prv.stdout);
    let stderr = String::from_utf8_lossy(&prv.stderr);
    assert!(
        prv.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_block_local_unpacked_array_in_always_comb_proves() {
    // Regression for Bug #28 (secworks/chacha): block-local unpacked array declared
    // inside `always @*` and accessed on both LHS and RHS in a for-loop.
    let sv = write_temp_sv(
        "local_unpacked_arr.sv",
        r#"
module local_unpacked_arr (
    input  logic [7:0] a0, a1, a2, a3,
    input  logic [1:0] sel,
    output logic [7:0] sum_o,
    output logic [7:0] picked_o
);
    always @* begin : blk
        integer i;
        reg [7:0] tmp [0:3];
        tmp[0] = a0 ^ 8'h5a;
        tmp[1] = a1 ^ 8'h5a;
        tmp[2] = a2 ^ 8'h5a;
        tmp[3] = a3 ^ 8'h5a;
        sum_o = tmp[0] + tmp[1] + tmp[2] + tmp[3];
        picked_o = tmp[sel];
    end

    always_comb begin
        assert(sum_o == ((a0 ^ 8'h5a) + (a1 ^ 8'h5a) + (a2 ^ 8'h5a) + (a3 ^ 8'h5a)));
        assert(picked_o == ((sel == 2'd0) ? (a0 ^ 8'h5a) :
                            (sel == 2'd1) ? (a1 ^ 8'h5a) :
                            (sel == 2'd2) ? (a2 ^ 8'h5a) : (a3 ^ 8'h5a)));
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_mux_of_concat_bit_ripple_no_false_comb_loop_proves() {
    // Regression for Bug #29 (pulp-platform/fpu_div_sqrt_mvp control_mvp.sv):
    // `q` is driven by a `case` (Mux of Concats) where bit 3 feeds stage 1 -> bit 2, etc.
    let sv = write_temp_sv(
        "mux_concat_ripple.sv",
        r#"
module mux_concat_ripple (
    input  logic       mode,
    input  logic [3:0] a,
    output logic [3:0] q_o
);
    logic [3:0] q;
    logic s0, s1, s2, s3;

    assign s0 = a[3];
    assign s1 = a[2] ^ q[3];
    assign s2 = a[1] ^ q[2];
    assign s3 = a[0] ^ q[1];

    always_comb begin
        case (mode)
            1'b0: q = {s0, s1, s2, s3};
            1'b1: q = {~s0, ~s1, ~s2, ~s3};
        endcase
    end

    assign q_o = q;

    always_comb begin
        if (!mode) begin
            assert(q_o[3] == a[3]);
            assert(q_o[2] == (a[2] ^ a[3]));
            assert(q_o[1] == (a[1] ^ a[2] ^ a[3]));
            assert(q_o[0] == (a[0] ^ a[1] ^ a[2] ^ a[3]));
        end
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_partial_async_reset_async2sync_btor2_no_panic() {
    // Regression for Bug #30 (pulp-platform/axi axi_demux_id_counters.sv):
    // Partial async reset leaves a reference to `orig_sig` inside `arst.reset_val`.
    // `async2sync` must rewrite `orig_sig` -> `q_reg` so `topo_sort_comb` and `dump-btor2` succeed.
    let sv = write_temp_sv(
        "partial_async_reset.sv",
        r#"
module partial_async_reset (
    input  logic       clk_i,
    input  logic       rst_ni,
    input  logic       en_i,
    input  logic [3:0] d_i,
    output logic [3:0] q_o
);
    logic [3:0] q;

    always_ff @(posedge clk_i or negedge rst_ni) begin
        if (!rst_ni) begin
            q[3] <= 1'b0;
        end else if (en_i) begin
            q <= d_i;
        end
    end

    assign q_o = q;

    always @(posedge clk_i) begin
        if (!rst_ni) begin
            assert(q_o[3] == 1'b0);
        end
    end
endmodule
"#,
    );
    let btor = Command::new(vf_bin())
        .args(["dump-btor2", sv.to_str().unwrap()])
        .output()
        .expect("run dump-btor2");
    assert!(
        btor.status.success(),
        "dump-btor2 failed: {}",
        String::from_utf8_lossy(&btor.stderr)
    );
    let prv = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run prove");
    let stdout = String::from_utf8_lossy(&prv.stdout);
    let stderr = String::from_utf8_lossy(&prv.stderr);
    assert!(
        prv.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_binary_tree_power_const_index_lzc_no_comb_loop_or_hang() {
    // Regression for Bugs #31 & #32 (pulp-platform/common_cells cc_lzc.sv):
    // Constant `2**level - 1 + l` indices on both LHS and RHS of a packed-vector binary tree
    // must fold statically in `try_eval_const`/`try_eval_i64` (no dynamic Mux blowup, no false loop).
    let sv = write_temp_sv(
        "lzc_tree_pow.sv",
        r#"
module lzc_tree_pow (
    input  logic [15:0] in_i,
    output logic        empty_o
);
    logic [15:0] sel_nodes;

    for (genvar level = 0; level < 4; level++) begin : g_levels
        if (level == 3) begin : g_last
            for (genvar k = 0; k < 2**level; k++) begin : g_l
                assign sel_nodes[2**level - 1 + k] = in_i[k*2] | in_i[k*2 + 1];
            end
        end else begin : g_mid
            for (genvar l = 0; l < 2**level; l++) begin : g_l
                assign sel_nodes[2**level - 1 + l] =
                    sel_nodes[2**(level + 1) - 1 + l*2] | sel_nodes[2**(level + 1) - 1 + l*2 + 1];
            end
        end
    end

    assign empty_o = ~sel_nodes[0];

    always_comb begin
        assert(empty_o == (in_i == 16'd0));
    end
endmodule
"#,
    );
    let prv = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run prove");
    let stdout = String::from_utf8_lossy(&prv.stdout);
    let stderr = String::from_utf8_lossy(&prv.stderr);
    assert!(
        prv.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_sby_read_define_and_blank_files_lines_proves() {
    // Regression for ZipCPU .sby parsing in sby.rs:
    // `read -define MACRO`, space-separated `-D MACRO`, `hierarchy -chparam`, and blank lines in `[files]`.
    let dir = std::env::temp_dir().join(format!("vf_sby_reg_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let sv_path = dir.join("sby_def_dut.v");
    std::fs::write(
        &sv_path,
        r#"
module sby_def_dut #(parameter [0:0] OPT_EN = 1'b1) (
    input  wire clk,
    input  wire rst,
    input  wire x,
    output reg  y
);
    initial y = 1'b0;
    always @(posedge clk)
        if (rst) y <= 1'b0;
        else if (OPT_EN) y <= x;
`ifdef FORMAL
`ifdef MY_ASSUME_MACRO
    always @(*) assume(rst || !x);
`else
    always @(*) assert(rst || !x);
`endif
    always @(posedge clk) assert(!y);
`endif
endmodule
"#,
    )
    .expect("write sv");
    let sby_path = dir.join("sby_def_dut.sby");
    std::fs::write(
        &sby_path,
        "[tasks]\nprf\n\n[options]\nmode prove\ndepth 5\n\n[engines]\nsmtbmc\n\n[script]\nread -define MY_ASSUME_MACRO\nread -formal -D EXTRA_DEF sby_def_dut.v\nhierarchy -top sby_def_dut -chparam OPT_EN 1\nprep -top sby_def_dut\n\n[files]\nsby_def_dut.v\n\n",
    )
    .expect("write sby");

    let out = Command::new(vf_bin())
        .args(["sby", sby_path.to_str().unwrap()])
        .output()
        .expect("run veloformal sby");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PASS"),
        "expected SBY PASS, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_disjoint_slice_multi_always_ff_merging_proves() {
    // Regression for Bug #33 (ZipCPU/dspfilters lfsr.v):
    // Separate clocked `always` blocks driving disjoint bit-slices of one register must merge.
    let sv = write_temp_sv(
        "disjoint_seq_ff.sv",
        r#"
module disjoint_seq_ff (
    input  logic       clk,
    input  logic       rst,
    input  logic [7:0] d_i,
    output logic [7:0] q_o
);
    logic [7:0] sreg;
    initial sreg = 8'h00;

    always @(posedge clk) begin
        if (rst) sreg[3:0] <= 4'hA;
        else     sreg[3:0] <= d_i[3:0];
    end

    always @(posedge clk) begin
        if (rst) sreg[7:4] <= 4'h5;
        else     sreg[7:4] <= d_i[7:4];
    end

    assign q_o = sreg;

    reg f_past_valid;
    initial f_past_valid = 1'b0;
    always @(posedge clk) f_past_valid <= 1'b1;

    always @(posedge clk) begin
        if (f_past_valid && $past(rst)) begin
            assert(q_o == 8'h5A);
        end
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run prove");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_initial_concat_lhs_and_replicate_rhs_proves() {
    // Regression for Bugs #34 & #38 (wbwatchdog.v, zipdma_rxgears.v, pipefetch.v):
    // `initial { a, b } = 2'b00;` and `initial r = {(4){1'b1}};` must set exact init values.
    let sv = write_temp_sv(
        "init_concat_rep.sv",
        r#"
module init_concat_rep (
    input  logic       clk,
    output logic       a,
    output logic       b,
    output logic [3:0] r
);
    initial { a, b } = 2'b00;
    initial r = {(4){1'b1}};

    always @(posedge clk) begin
        a <= a;
        b <= b;
        r <= r;
    end

    always @(*) begin
        assert(!a && !b && r == 4'hF);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run prove");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_identity_self_assign_on_anyseq_wire_no_comb_loop() {
    // Regression for Bug #35 (ZipCPU/wbuart32 axiluart.v):
    // `assign w = w;` on an unconstrained wire must be skipped instead of forming a comb loop.
    let sv = write_temp_sv(
        "identity_self_assign.sv",
        r#"
module identity_self_assign (
    input  logic a,
    output logic y
);
    (* anyseq *) wire w;
    assign w = w;
    assign y = a ^ w ^ w;

    always_comb begin
        assert(y == a);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run prove");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_mem_element_bit_select_lhs_write_proves() {
    // Regression for Bug #36 (ZipCPU/wb2axip axilxbar.v & wbxbar.v):
    // `mem[addr][bit] <= val;` read-modify-write on unpacked array elements.
    let sv = write_temp_sv(
        "mem_bit_select_lhs.sv",
        r#"
module mem_bit_select_lhs (
    input  logic       clk,
    input  logic       we,
    input  logic [1:0] addr,
    input  logic [1:0] bit_idx,
    output logic [3:0] rd_o
);
    logic [3:0] mem [0:3];
    integer i;
    initial begin
        for (i = 0; i < 4; i = i + 1) mem[i] = 4'h0;
    end

    always @(posedge clk) begin
        if (we) begin
            mem[addr][bit_idx] <= 1'b1;
            mem[addr][0] <= 1'b1;
        end
    end

    assign rd_o = mem[addr];

    reg f_past_valid;
    initial f_past_valid = 1'b0;
    always @(posedge clk) f_past_valid <= 1'b1;

    always @(posedge clk) begin
        if (f_past_valid && $past(we) && addr == $past(addr)) begin
            assert(rd_o[0] == 1'b1);
        end
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run prove");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_logic_and_const_zero_eliminates_false_comb_loop() {
    // Regression for Bug #39 (ZipCPU/wb2axip sfifo.v + axisbroadcast.v):
    // `(i_rd && 1'b0) ? 1'b0 : r_full` must fold `&& 1'b0` -> `1'b0` before topo_sort_comb.
    let sv = write_temp_sv(
        "const_zero_no_loop.sv",
        r#"
module const_zero_no_loop #(parameter [0:0] OPT_WRITE_ON_FULL = 1'b0) (
    input  logic clk,
    input  logic r_full,
    output logic o_full,
    output logic i_rd
);
    assign o_full = (i_rd && OPT_WRITE_ON_FULL) ? 1'b0 : r_full;
    assign i_rd   = !o_full;

    always_comb begin
        assert(o_full == r_full);
        assert(i_rd == !r_full);
    end
endmodule
"#,
    );
    let out = Command::new(vf_bin())
        .args(["prove", sv.to_str().unwrap()])
        .output()
        .expect("run prove");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED, got stdout={stdout} stderr={stderr}"
    );
}

#[test]
fn test_sby_pycode_block_chparam_per_task_proves() {
    // Regression for SymbiYosys `--pycode-begin-- ... --pycode-end--` blocks in sby.rs:
    // verifies `tags`, `task`, and `output(cmd)` emit per-task `-chparam` overrides.
    let dir = std::env::temp_dir().join(format!("vf_sby_pycode_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let sv_path = dir.join("pycode_dut.v");
    std::fs::write(
        &sv_path,
        r#"
module pycode_dut #(parameter [0:0] OPT_EXPECT_ONE = 1'b0) (
    input  wire clk,
    output reg  q
);
    initial q = OPT_EXPECT_ONE;
    always @(posedge clk) q <= OPT_EXPECT_ONE;
`ifdef FORMAL
    always @(*) assert(q == OPT_EXPECT_ONE);
`endif
endmodule
"#,
    )
    .expect("write sv");
    let sby_path = dir.join("pycode_dut.sby");
    std::fs::write(
        &sby_path,
        "[tasks]\nt_zero\nt_one opt_one\n\n[options]\nmode prove\ndepth 4\n\n[engines]\nsmtbmc\n\n[script]\nread -formal pycode_dut.v\n--pycode-begin--\ncmd = \"hierarchy -top pycode_dut\"\ncmd += \" -chparam OPT_EXPECT_ONE %d\" % (1 if \"opt_one\" in tags else 0)\noutput(cmd)\n--pycode-end--\nprep -top pycode_dut\n\n[files]\npycode_dut.v\n",
    )
    .expect("write sby");

    let out = Command::new(vf_bin())
        .args(["sby", sby_path.to_str().unwrap()])
        .output()
        .expect("run veloformal sby");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("SBY [t_zero] PASS") && stdout.contains("SBY [t_one] PASS"),
        "expected both pycode tasks to PASS, got stdout={stdout} stderr={stderr}"
    );
}








