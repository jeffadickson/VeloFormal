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
