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
fn test_static_audit_semantic_correctness_regressions() {
    // Formal proof regression covering critical Slang & Rust frontend + lower.rs fixes:
    // 1. Unbased unsized '1 fills all bits (not 8'h01)
    // 2. Signed constant comparisons (< 0, 8'sh80 < 8'sh01) & signed widening assignment
    // 3. Non-constant signed'(x), unsigned'(x), and width 16'(x) casts
    // 4. Octal literal 8'o77 == 8'h3F (not decimal 77)
    // 5. Early return in SystemVerilog functions (`if (sel) return a; return b;`)
    // 6. Wildcard mask widening (`!(8'b1111_1000 ==? 4'b1??0)` and `case inside`)
    // 7. Mixed signed/unsigned widening (`4'sb1111 + 8'd0 == 8'h0F`, NOT `8'hFF`)
    // 8. `int unsigned` / `byte unsigned` unsigned comparisons + `time` 64-bit width
    // 9. For-loop compound step (`i += 2`)
    // 10. Non-zero lower-bound unpacked memory (`mem [4:7]`) reads & writes
    // 11. Submodule function param/signal shadowing & 3-event sensitivity list
    let sv = write_temp_sv(
        "static_audit_regressions.sv",
        r#"
module audit_sub (
    input  logic [7:0] N,
    input  logic [7:0] x,
    output logic [7:0] out_n,
    output logic [7:0] out_fn
);
    function automatic logic [7:0] pick(input logic sel, input logic [7:0] x, input logic [7:0] y);
        if (sel)
            return x;
        return y;
    endfunction

    assign out_n  = N;
    assign out_fn = pick(1'b1, 8'hA5, 8'h3C);
endmodule

module static_audit_top #(
    parameter int N = 99
) (
    input  logic              clk,
    input  logic              rst1,
    input  logic              rst2,
    input  logic              sel,
    input  logic [7:0]        a,
    input  logic [7:0]        b,
    input  logic signed [7:0] sa,
    input  byte unsigned      bu,
    input  logic [1:0]        addr_off,
    output logic [7:0]        all_ones,
    output logic signed [15:0] wide_s,
    output logic [15:0]       cast16,
    output logic [7:0]        oct_v,
    output logic [7:0]        early_ret,
    output logic [7:0]        step_sum,
    output logic [7:0]        mem_out,
    output logic [7:0]        sub_n,
    output logic [7:0]        sub_fn
);
    // 1. Unbased unsized '1
    assign all_ones = '1;
    logic [7:0] tern_ones;
    assign tern_ones = sel ? '1 : '0;

    // 2. Signed widening assignment
    assign wide_s = sa;

    // 3. Width and sign casts
    assign cast16 = 16'(a);
    logic s_lt_zero, u_lt_zero;
    assign s_lt_zero = signed'(8'h80) < 0;
    assign u_lt_zero = unsigned'(sa) < 8'd0;

    // 4. Octal literal
    assign oct_v = 8'o77;

    // 5. Early return in SV function
    function automatic logic [7:0] early_fn(input logic s, input logic [7:0] x, input logic [7:0] y);
        if (s)
            return x;
        return y;
    endfunction
    assign early_ret = early_fn(sel, a, b);

    // 6. Wildcard mask widening (==? and case inside)
    logic wild_bad_match, wild_good_match;
    assign wild_bad_match  = (8'b1111_1000 ==? 4'b1??0);
    assign wild_good_match = (8'b0000_1010 ==? 4'b1??0);

    logic [7:0] case_inside_o;
    always_comb begin
        case (a) inside
            4'b1??0: case_inside_o = 8'h11;
            default: case_inside_o = 8'h22;
        endcase
    end

    // 7. Mixed signed/unsigned widening
    logic [7:0] mixed_add;
    assign mixed_add = 4'sb1111 + 8'd0;

    // 8. byte unsigned & time width
    time t_val;
    assign t_val = 64'h0123_4567_89AB_CDEF;

    // 9. For-loop compound step i += 2 (0 + 2 + 4 + 6 = 12)
    always_comb begin
        step_sum = 8'd0;
        for (int i = 0; i < 8; i += 2) begin
            step_sum = step_sum + i[7:0];
        end
    end

    // 10. Non-zero lower-bound unpacked memory [4:7]
    logic [7:0] mem [4:7];
    always_ff @(posedge clk or posedge rst1 or posedge rst2) begin
        if (rst1 || rst2) begin
            mem[4] <= 8'h44;
            mem[5] <= 8'h55;
            mem[6] <= 8'h66;
            mem[7] <= 8'h77;
        end else begin
            mem[4 + {30'd0, addr_off}] <= a;
        end
    end
    assign mem_out = mem[4];

    // 11. Submodule shadowing (parent param N=99 must NOT shadow child signal N; child signal x must NOT shadow fn param x)
    audit_sub u_sub (
        .N(a),
        .x(b),
        .out_n(sub_n),
        .out_fn(sub_fn)
    );

    always_comb begin
        assert(all_ones == 8'hFF);
        assert((a & '1) == a);
        assert(tern_ones == (sel ? 8'hFF : 8'h00));
        assert((sa < 0) == sa[7]);
        assert(8'sh80 < 8'sh01);
        assert(wide_s[15] == sa[7]);
        assert(cast16 == {8'h00, a});
        assert(s_lt_zero == 1'b1);
        assert(u_lt_zero == 1'b0);
        assert(oct_v == 8'h3F);
        assert(early_ret == (sel ? a : b));
        assert(!wild_bad_match);
        assert(wild_good_match);
        assert(a == 8'b1111_1000 ? (case_inside_o == 8'h22) : 1'b1);
        assert(mixed_add == 8'h0F);
        assert(!(bu < 8'd0));
        assert(t_val[63:32] == 32'h0123_4567);
        assert(step_sum == 8'd12);
        assert(sub_n == a);
        assert(sub_fn == 8'hA5);
    end
endmodule
"#,
    );

    let out = Command::new(vf_bin())
        .args(["prove", "--top", "static_audit_top", sv.to_str().unwrap()])
        .output()
        .expect("run veloformal prove");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("PROVED"),
        "expected PROVED on static_audit_top, got stdout={stdout} stderr={stderr}"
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
fn test_btor2_init_const_before_state_and_display_in_always_ff() {
    let sv = write_temp_sv(
        "btor2_init_display.sv",
        r#"
module btor2_init_display (
    input  logic clk,
    input  logic inc,
    output logic [3:0] cnt
);
    initial cnt = 4'd0;

    always_ff @(posedge clk) begin
        if (inc && cnt < 4'd10)
            cnt <= cnt + 4'd1;
    end

    always_ff @(negedge clk) begin
        if (cnt == 4'd15 && inc)
            $display("%m overflow at %t", $time);
    end

    always @(posedge clk) begin
        assert(cnt <= 4'd10);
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
    let btor_txt = String::from_utf8_lossy(&btor.stdout);
    for line in btor_txt.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.get(1).copied() == Some("init") && cols.len() >= 5 {
            let state_id: usize = cols[3].parse().expect("state id");
            let val_id: usize = cols[4].parse().expect("init val id");
            assert!(
                state_id > val_id,
                "BTOR2 init requires state_id ({state_id}) > init_val_id ({val_id}) in line: {line}"
            );
        }
    }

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
fn test_typedef_cast_submod_input_is_net_and_default_clocking_dual_edge() {
    // 1. Typedef / enum cast around part-select preserves full width
    let cast_sv = write_temp_sv(
        "enum_cast_slice.sv",
        r#"
package cast_pkg;
    typedef enum logic [6:0] { OP_LUI = 7'h37, OP_OP = 7'h33 } op_e;
endpackage
module enum_cast_slice (
    input  logic [31:0] instr,
    output logic        is_op
);
    import cast_pkg::*;
    op_e op;
    always_comb begin
        op = op_e'(instr[6:0]);
        is_op = (op == OP_OP);
    end
endmodule
"#,
    );
    let ir_out = Command::new(vf_bin())
        .args(["dump-ir", "--top", "enum_cast_slice", cast_sv.to_str().unwrap()])
        .output()
        .expect("run dump-ir on enum_cast_slice");
    assert!(ir_out.status.success());
    let ir_txt = String::from_utf8_lossy(&ir_out.stdout);
    assert!(
        ir_txt.contains("[6:0]") && !ir_txt.contains("zext("),
        "expected [6:0] slice without truncation to [0:0], got:\n{ir_txt}"
    );

    // 2. Unconnected submodule input port remains an unconstrained BTOR2 input, not AnyConst state
    let sub_sv = write_temp_sv(
        "sub_in.sv",
        r#"
module leaf(input logic clk, input logic [3:0] ext_in, output logic [3:0] y);
    always_comb y = ext_in;
endmodule
module sub_in_top(input logic clk, output logic [3:0] y);
    wire [3:0] open_w;
    leaf u(.clk(clk), .ext_in(open_w), .y(y));
    always @(posedge clk) assert(1'b1);
endmodule
"#,
    );
    let btor_out = Command::new(vf_bin())
        .args(["dump-btor2", "--top", "sub_in_top", sub_sv.to_str().unwrap()])
        .output()
        .expect("run dump-btor2 on sub_in_top");
    assert!(btor_out.status.success());
    let btor_txt = String::from_utf8_lossy(&btor_out.stdout);
    assert!(
        !btor_txt.lines().any(|l| l.contains(" state ") && l.contains("u.ext_in")),
        "unconnected submodule input u.ext_in must not become AnyConst state:\n{btor_txt}"
    );

    // 3. default clocking + default disable iff + @(negedge clk) dual-edge proof
    let dual_sv = write_temp_sv(
        "dual_edge_sva.sv",
        r#"
module dual_edge_sva(
    input logic clk,
    input logic rstn,
    input logic req,
    input logic gnt
);
    default clocking cb @(posedge clk); endclocking
    default disable iff (!rstn);

    initial assume (!rstn);

    logic rstn_at_posedge;
    always_ff @(posedge clk) rstn_at_posedge <= rstn;
    a_rstn_sync: assume property (@(negedge clk) disable iff (0) rstn |-> rstn_at_posedge);

    logic [8:0] beat;
    always_ff @(posedge clk) begin
        if (!rstn) beat <= 9'd0;
        else if (req && gnt) beat <= 9'd0;
        else if (req) beat <= beat + 9'd1;
    end
    a_beat_small: assume property (req && gnt |-> beat <= 9'd1);
    a_beat_bounded: assert property (req && gnt |-> beat <= 9'd255);
endmodule
"#,
    );
    let prv = Command::new(vf_bin())
        .args(["prove", "--top", "dual_edge_sva", "--depth", "6", dual_sv.to_str().unwrap()])
        .output()
        .expect("run prove on dual_edge_sva");
    let prv_stdout = String::from_utf8_lossy(&prv.stdout);
    let prv_stderr = String::from_utf8_lossy(&prv.stderr);
    assert!(
        prv.status.success() && prv_stdout.contains("PROVED"),
        "expected PROVED on dual_edge_sva, got stdout={prv_stdout} stderr={prv_stderr}"
    );
}

#[test]
fn test_genvar_shadowed_by_procedural_for_loop_var() {
    let sv = write_temp_sv(
        "genvar_for_shadow.sv",
        r#"
module sub_loop (
    input  logic [3:0] valid_vec,
    output logic [3:0] onehot_wen
);
    logic found;
    always_comb begin
        found = 1'b0;
        for (int i = 0; i < 4; i++) begin
            if (!found && valid_vec[i]) begin
                onehot_wen[i] = 1'b1;
                found = 1'b1;
            end else begin
                onehot_wen[i] = 1'b0;
            end
        end
    end
endmodule

module top_genvar_for_shadow (
    input  logic [1:0][3:0] in_vec,
    output logic [1:0][3:0] out_wen
);
    for (genvar i = 0; i < 2; i++) begin : g
        sub_loop u_sub (
            .valid_vec (in_vec[i]),
            .onehot_wen(out_wen[i])
        );
    end
endmodule
"#,
    );
    for fe in ["rust", "cpp", "csharp"] {
        let out = Command::new(vf_bin())
            .args([
                "inspect",
                "--no-formal",
                "--frontend",
                fe,
                "--top",
                "top_genvar_for_shadow",
                sv.to_str().unwrap(),
            ])
            .output()
            .expect("run inspect");
        assert!(
            out.status.success(),
            "[{fe}] expected success on shadowed loop var, got stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn test_fuzz_semantic_regressions_genvar_shadow_if_arr_inout_and_struct_stream() {
    let sv = write_temp_sv(
        "fuzz_semantic_regressions.sv",
        r#"
typedef struct packed { logic [3:0] hi; logic [3:0] lo; } fz_pair_t;
interface fz_if #(parameter int DW = 4);
    logic [DW-1:0] fwd;
    logic [DW-1:0] rev;
    logic          en;
endinterface
module fz_if_arr_sub #(parameter int DW = 4) (fz_if bus [1:0]);
    assign bus[0].rev = bus[0].en ? DW'(bus[0].fwd + DW'(3)) : bus[0].fwd;
    assign bus[1].rev = bus[1].en ? (bus[1].fwd ^ DW'(5)) : ~bus[1].fwd;
endmodule
module fz_leaf #(parameter int LW = 4, parameter type T = logic [LW-1:0], parameter int BIAS = 1) (
    input  T d_in,
    output logic [LW-1:0] d_out
);
    logic [LW+1:2] nz_v;
    logic [LW-1:0] acc;
    always_comb begin
        nz_v = LW'(d_in) ^ LW'(BIAS);
        acc = nz_v;
        for (int i = 0; i < 2; i++) begin
            acc = {acc[0], acc[LW-1:1]} ^ LW'(i + BIAS);
        end
        d_out = acc;
    end
endmodule
module fz_top #(parameter int W = 8) (
    input  logic [W-1:0] a,
    input  logic [W-1:0] b,
    input  logic sel,
    output logic [W-1:0] y_hier,
    output logic [W/2-1:0] y_if,
    output logic [W/2-1:0] y_stream
);
    fz_pair_t ps_w;
    assign ps_w.hi = a[W-1:W/2];
    assign ps_w.lo = a[W/2-1:0];
    assign y_stream = {<<{ps_w.hi}};

    typedef logic [W/2-1:0] half_t;
    logic [1:0][W/2-1:0] lanes;
    for (genvar i = 0; i < 2; i++) begin : g_sub
        fz_leaf #(.LW(W/2), .T(half_t), .BIAS(i + 3)) u_leaf (
            .d_in (a[i*(W/2) +: (W/2)]),
            .d_out(lanes[i])
        );
    end
    assign y_hier = {lanes[1], lanes[0]};

    fz_if #(W/2) u_arr [1:0] ();
    assign u_arr[0].fwd = a[W/2-1:0];
    assign u_arr[0].en  = sel;
    assign u_arr[1].fwd = b[W/2-1:0];
    assign u_arr[1].en  = ~sel;
    fz_if_arr_sub #(W/2) u_sub (.bus(u_arr));
    assign y_if = u_arr[0].rev ^ u_arr[1].rev;
endmodule
"#,
    );
    // Also prove exact RTL equivalence across golden behavioral calculation
    let ref_sv = write_temp_sv(
        "fuzz_semantic_regressions_ref.sv",
        r#"
module fz_ref #(parameter int W = 8) (
    input  logic [W-1:0] a,
    input  logic [W-1:0] b,
    input  logic sel,
    output logic [W-1:0] y_hier,
    output logic [W/2-1:0] y_if,
    output logic [W/2-1:0] y_stream
);
    assign y_stream = {a[4], a[5], a[6], a[7]};
    assign y_if = (sel ? 4'(a[3:0] + 4'd3) : a[3:0]) ^ (~sel ? (b[3:0] ^ 4'd5) : ~b[3:0]);
    function automatic [3:0] leaf_fn(input [3:0] d, input int bias);
        logic [3:0] acc;
        acc = d ^ 4'(bias);
        for (int i = 0; i < 2; i++) begin
            acc = {acc[0], acc[3:1]} ^ 4'(i + bias);
        end
        return acc;
    endfunction
    assign y_hier = {leaf_fn(a[7:4], 4), leaf_fn(a[3:0], 3)};
endmodule
"#,
    );
    for fe in ["rust", "cpp", "csharp"] {
        let eq = Command::new(vf_bin())
            .args([
                "equiv",
                "--gold",
                ref_sv.to_str().unwrap(),
                "--gate",
                sv.to_str().unwrap(),
                "--gold-top",
                "fz_ref",
                "--gate-top",
                "fz_top",
                "--gold-frontend",
                "rust",
                "--gate-frontend",
                fe,
                "--depth",
                "2",
            ])
            .output()
            .expect("run equiv");
        let stdout = String::from_utf8_lossy(&eq.stdout);
        let stderr = String::from_utf8_lossy(&eq.stderr);
        assert!(
            eq.status.success() && stdout.contains("EQUIVALENT"),
            "[{fe}] expected EQUIVALENT on fuzz_semantic_regressions, got stdout={stdout} stderr={stderr}"
        );
    }
}











// ---------------------------------------------------------------------------
// Tier 1 slang-unittests lowering gaps (IDs 4, 115, 176, 212)
// ---------------------------------------------------------------------------

fn dump_ir_ok(name: &str, sv_src: &str, top: Option<&str>) -> String {
    let sv = write_temp_sv(name, sv_src);
    let mut args = vec!["dump-ir".to_string()];
    if let Some(t) = top {
        args.push("--top".into());
        args.push(t.into());
    }
    args.push(sv.to_str().unwrap().into());
    let out = Command::new(vf_bin()).args(&args).output().expect("run veloformal");
    assert!(
        out.status.success(),
        "dump-ir failed for {name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn test_tier1_sequence_and_property_instances_cross_module() {
    let ir = dump_ir_ok(
        "tier1_id4.sv",
        r#"
module m;
    assert property (n.a(3));
    assert property (b);
    logic c, d;
    sequence b; ##1 c ##1 d; endsequence
endmodule
module n;
    logic c, d;
    property a(int i, foo = 1); ##1 c ##1 d ##1 i > 0; endproperty
endmodule
"#,
        None,
    );
    assert!(ir.contains("assert \"assert_0@"), "{ir}");
    assert!(ir.contains("assert \"assert_1@"), "{ir}");
}

#[test]
fn test_tier1_virtual_interface_array_concat_is_skipped() {
    let ir = dump_ir_ok(
        "tier1_id115.sv",
        r#"
interface I; endinterface
module m;
    virtual I i[3];
    I i1();
    I i2 [2] ();
    assign i = {i1, i2};
endmodule
"#,
        Some("m"),
    );
    assert!(ir.contains("module \\m"), "{ir}");
}

#[test]
fn test_tier1_root_in_port_connection() {
    let ir = dump_ir_ok(
        "tier1_id176.sv",
        r#"
module M;
    N n1($root.M.n1.foo);
    N n2(M.n1.foo);
endmodule
module N(input logic f);
    logic foo;
endmodule
"#,
        Some("M"),
    );
    assert!(ir.contains("connect \\n1.f = \\n1.foo"), "{ir}");
    assert!(ir.contains("connect \\n2.f = \\n1.foo"), "{ir}");
}

#[test]
fn test_tier1_system_timing_check_delayed_nets() {
    let ir = dump_ir_ok(
        "tier1_id212.sv",
        r#"
module m(input a, clk, data, output b);
    reg notify; wire bar; wire [1:0] w;
    specify
        specparam tSU = 1, tHLD = 3:4:5;
        $setuphold(posedge clk, data, tSU, tHLD, notify, 0:1:0, bar, dclk, ddata);
    endspecify
    wire x = dclk;
    wire y = ~ddata;
endmodule
"#,
        Some("m"),
    );
    assert!(ir.contains("wire width 1 \\dclk"), "{ir}");
    assert!(ir.contains("connect \\x = \\dclk"), "{ir}");
}

#[test]
fn test_corpus_400_cva6_hier_probe_and_veer_iface_array_modport() {
    // Regression for the last 7 harnessed 400-module corpus failures:
    // 1. CVA6 `instr_tracer_i` passing unresolved hierarchical debug probe
    //    `ex_stage_i.lsu_i.i_store_unit.store_buffer_i.valid_i` (6 CVA6 tops).
    // 2. VeeR EL2 `el2_tmr_complex` passing interface-array modport `mem_export_veer.veer_iccm_sink`
    //    to an unbundled submodule port.
    let sv_src = r#"
interface el2_mem_if;
    logic valid;
    modport veer_iccm_sink(input valid);
endinterface

module tracer_stub(input logic st_valid, input logic iccm_port);
endmodule

module sub_lsu(input logic clk, input logic d, output logic q);
    assign q = d;
endmodule

module corpus_400_hier_top(input logic clk, input logic d, output logic q);
    sub_lsu ex_stage_i(.clk(clk), .d(d), .q(q));
    el2_mem_if mem_export_veer[2:0]();
    assign mem_export_veer[0].valid = d;
    tracer_stub u_tr(
        .st_valid(ex_stage_i.lsu_i.i_store_unit.store_buffer_i.valid_i),
        .iccm_port(mem_export_veer.veer_iccm_sink)
    );
endmodule
"#;
    let sv = write_temp_sv("corpus_400_hier_top.sv", sv_src);
    for fe in ["rust", "cpp", "csharp"] {
        let out = Command::new(vf_bin())
            .args([
                "dump-btor2",
                "--frontend",
                fe,
                "--top",
                "corpus_400_hier_top",
                sv.to_str().unwrap(),
            ])
            .output()
            .expect("run dump-btor2");
        assert!(
            out.status.success(),
            "[{fe}] expected valid BTOR2 on corpus_400_hier_top, stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        let btor = String::from_utf8_lossy(&out.stdout);
        assert!(btor.contains("sort bitvec"), "[{fe}] empty BTOR2:\n{btor}");
    }
}
