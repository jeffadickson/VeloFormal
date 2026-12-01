// Comprehensive IEEE 1800 SystemVerilog Torture Gauntlet for VeloFormal (`vf-slang` + `vf-ir` + solvers).
// Exercises all unary/binary/reduction/signed/wildcard/implication/power/streaming operators,
// system functions, localparam 1D/2D LUTs, pure/const functions, block-local variables,
// disjoint 2D packed-array round chains, combinational unpacked arrays, byte-enable RAM writes,
// zero-count replications, dead-branch OOB slices, casez/inside/repeat/for, and formal properties.

package sv_torture_pkg;
  typedef enum logic [1:0] {
    OP_ADD = 2'd0,
    OP_SUB = 2'd1,
    OP_XOR = 2'd2,
    OP_SH  = 2'd3
  } op_e;

  typedef struct packed {
    logic [3:0] hi;
    logic [3:0] lo;
  } byte_pair_t;

  function automatic logic [3:0] perm4_fn(logic [3:0] s, logic [3:0][1:0] p);
    logic [3:0] res;
    res = 4'd0;
    for (int k = 0; k < 4; k++) begin
      res[p[k]] = s[k];
    end
    return res;
  endfunction
endpackage

module sv_torture_leaf (
  input  logic       clk_i,
  input  logic       rst_ni,
  input  logic [7:0] d_i,
  output logic [7:0] q_o
);
  always_ff @(posedge clk_i or negedge rst_ni) begin
    if (!rst_ni) q_o <= 8'd0;
    else         q_o <= d_i;
  end
endmodule

module sv_torture_gauntlet
  import sv_torture_pkg::*;
#(
  parameter int  W           = 8,
  parameter bit  OPT_INIT    = 1'b1,
  parameter bit  OPT_EXTRA   = 1'b0
) (
  input  logic               clk_i,
  input  logic               rst_ni,
  input  logic [7:0]         a_i,
  input  logic [7:0]         b_i,
  input  logic signed [7:0]  sa_i,
  input  logic [2:0]         sh_i,
  input  logic [3:0]         nib_i,
  input  logic [1:0]         rnd_i,
  input  logic               we_i,
  input  logic [3:0]         addr_i,
  input  logic [3:0]         wstrb_i,
  input  logic [31:0]        wdata_i,
  input  logic [0:0]         single_bit_i,
  output logic [7:0]         leaf_q_o
);

  // -------------------------------------------------------------------------
  // 1. Submodule hierarchy (verifies hierarchical clock & rst_ni introspection)
  // -------------------------------------------------------------------------
  sv_torture_leaf u_leaf (
    .clk_i  (clk_i),
    .rst_ni (rst_ni),
    .d_i    (a_i),
    .q_o    (leaf_q_o)
  );

  // -------------------------------------------------------------------------
  // 2. Unary & reduction operators (~, !, -, +, &, ~&, |, ~|, ^, ~^)
  // -------------------------------------------------------------------------
  wire       red_and  = &nib_i;
  wire       red_nand = ~&nib_i;
  wire       red_or   = |nib_i;
  wire       red_nor  = ~|nib_i;
  wire       red_xor  = ^nib_i;
  wire       red_xnor = ~^nib_i;

  always_comb begin
    assert(red_nand == ~red_and);
    assert(red_nor  == ~red_or);
    assert(red_xnor == ~red_xor);
    assert(red_and  == (nib_i == 4'hF));
    assert(red_nor  == (nib_i == 4'h0));
  end

  // -------------------------------------------------------------------------
  // 3. Binary, signed shift (>>>), power (**), wildcard (==?), streaming ({<<{}})
  // -------------------------------------------------------------------------
  wire signed [7:0] ashr_res = sa_i >>> 2;
  wire [7:0]        pow2_res = 8'd2 ** sh_i;
  wire [7:0]        cube_res = nib_i ** 4'd3;
  wire [3:0]        rev_nib  = {<<{nib_i}};
  wire              wild_eq  = (a_i ==? 8'b1010_????);

  always_comb begin
    assert(ashr_res == {sa_i[7], sa_i[7], sa_i[7:2]});
    assert(pow2_res == (8'd1 << sh_i));
    assert(cube_res == (nib_i * nib_i * nib_i));
    assert(rev_nib  == {nib_i[0], nib_i[1], nib_i[2], nib_i[3]});
    assert(wild_eq  == (a_i[7:4] == 4'b1010));
  end

  // -------------------------------------------------------------------------
  // 4. System functions ($clog2 const+dyn, $bits, $low/$high/$size, $onehot/0,
  //    $countones, $isunknown, $signed/$unsigned)
  // -------------------------------------------------------------------------
  wire [3:0] clog2_const = $clog2(W);
  wire [3:0] clog2_dyn   = $clog2(nib_i);
  wire [7:0] bits_w      = $bits(a_i);
  wire [7:0] low_w       = $low(a_i);
  wire [7:0] high_w      = $high(a_i);
  wire [7:0] size_w      = $size(a_i);
  wire [3:0] ones_cnt    = $countones(nib_i);

  always_comb begin
    assert(clog2_const == 4'd3);
    assert(bits_w == 8'd8);
    assert(low_w  == 8'd0);
    assert(high_w == 8'd7);
    assert(size_w == 8'd8);
    assert(!$isunknown(a_i));
    assert($onehot(nib_i)  == (ones_cnt == 4'd1));
    assert($onehot0(nib_i) == (ones_cnt <= 4'd1));
    if (nib_i <= 4'd1)      assert(clog2_dyn == 4'd0);
    else if (nib_i == 4'd2) assert(clog2_dyn == 4'd1);
    else if (nib_i <= 4'd4) assert(clog2_dyn == 4'd2);
    else if (nib_i <= 4'd8) assert(clog2_dyn == 4'd3);
    else                    assert(clog2_dyn == 4'd4);
  end

  // -------------------------------------------------------------------------
  // 5. Parameterized edge cases: {0{1'b0}} zero replication + dead OOB slices
  // -------------------------------------------------------------------------
  wire [W-1:0] zero_rep_w   = {{W-8{1'b0}}, a_i};
  wire [7:0]   dead_range_w = OPT_EXTRA ? a_i[8 +: 8] : a_i;
  wire         dead_bit_w   = OPT_EXTRA ? single_bit_i[1] : single_bit_i[0];

  always_comb begin
    assert(zero_rep_w   == a_i);
    assert(dead_range_w == a_i);
    assert(dead_bit_w   == single_bit_i[0]);
  end

  // -------------------------------------------------------------------------
  // 6. 1D & 2D localparam ConstArray LUTs (static + dynamic) & const SV function
  // -------------------------------------------------------------------------
  localparam int MAT [2][2] = '{ '{1, 2}, '{3, 4} };
  localparam logic [7:0] RC [4] = '{ 8'h11, 8'h22, 8'h33, 8'h44 };

  function automatic logic [7:0] const_lut_fn(input int idx);
    logic [7:0] tmp [0:1];
    tmp[0] = RC[idx];
    tmp[1] = 8'h0F;
    return tmp[0] ^ tmp[1];
  endfunction

  wire [7:0] const_fn_w = const_lut_fn(2);
  logic [7:0] mat_sum, dyn_rc;

  always_comb begin
    automatic logic [7:0] acc = 8'd0;
    for (int x = 0; x < 2; x++) begin
      for (int y = 0; y < 2; y++) begin
        acc += MAT[x][y][7:0];
      end
    end
    mat_sum = acc;
    dyn_rc  = RC[rnd_i];
  end

  always_comb begin
    assert(const_fn_w == (8'h33 ^ 8'h0F));
    assert(mat_sum    == 8'd10);
    if (rnd_i == 2'd0)      assert(dyn_rc == 8'h11);
    else if (rnd_i == 2'd1) assert(dyn_rc == 8'h22);
    else if (rnd_i == 2'd2) assert(dyn_rc == 8'h33);
    else                    assert(dyn_rc == 8'h44);
  end

  // -------------------------------------------------------------------------
  // 7. Block-local automatic vars, local slice writes, indirect func BitSelect
  // -------------------------------------------------------------------------
  localparam logic [3:0][1:0] REV_PERM = { 2'd0, 2'd1, 2'd2, 2'd3 };
  wire [3:0] perm_out = perm4_fn(nib_i, REV_PERM);

  byte_pair_t bp;
  logic [7:0] local_sliced;

  always_comb begin
    automatic logic [7:0] tmp = 8'd0;
    tmp[7:4] = a_i[7:4];
    tmp[3:0] = b_i[3:0];
    if (rnd_i[0]) begin
      tmp[0] = 1'b1;
    end
    local_sliced = tmp;

    bp.hi = a_i[7:4];
    bp.lo = b_i[3:0];
  end

  always_comb begin
    assert(perm_out == rev_nib);
    assert(bp == {a_i[7:4], b_i[3:0]});
    if (rnd_i[0])
      assert(local_sliced == {a_i[7:4], b_i[3:1], 1'b1});
    else
      assert(local_sliced == {a_i[7:4], b_i[3:0]});
  end

  // -------------------------------------------------------------------------
  // 8. Combinational unpacked array + disjoint 2D packed-array round chain
  // -------------------------------------------------------------------------
  wire [1:0] stage_u [0:1];
  assign stage_u[0][0]   = nib_i[0] | nib_i[1];
  assign stage_u[0][1]   = nib_i[2] | nib_i[3];
  assign stage_u[1][1:0] = stage_u[0];

  logic [2:0][7:0] round_chain;
  assign round_chain[0] = a_i;

  for (genvar k = 1; k <= 2; k++) begin : gen_rc
    logic [7:0] xored;
    assign xored = round_chain[k-1] ^ b_i;
    always_comb begin
      automatic logic [7:0] rot;
      for (int bit_i = 0; bit_i < 8; bit_i++) begin
        rot[bit_i] = xored[(bit_i + 1) % 8];
      end
      round_chain[k] = rot;
    end
  end

  always_comb begin
    automatic logic [7:0] x1, r1, x2, r2;
    assert(stage_u[1][0] == (nib_i[0] | nib_i[1]));
    assert(stage_u[1][1] == (nib_i[2] | nib_i[3]));
    x1 = a_i ^ b_i;
    r1 = {x1[0], x1[7:1]};
    x2 = r1 ^ b_i;
    r2 = {x2[0], x2[7:1]};
    assert(round_chain[2] == r2);
  end

  // -------------------------------------------------------------------------
  // 9. Scratch var & bit-by-bit muxed loop in always @* (no false comb loop),
  //    plus casez, case inside with ranges, and repeat loop
  // -------------------------------------------------------------------------
  integer scratch_tmp;
  logic [3:0] bit_mux_out;
  logic [1:0] inside_cat;
  logic [3:0] repeat_sum;

  always @* begin
    bit_mux_out = 4'd0;
    for (int i = 0; i < 4; i++) begin
      if (a_i[i]) bit_mux_out[i] = b_i[i];
      else        bit_mux_out[i] = 1'b0;
    end

    if (rnd_i[0]) begin
      scratch_tmp = {28'd0, nib_i};
    end

    case (nib_i) inside
      4'd0:        inside_cat = 2'd0;
      [4'd1:4'd7]: inside_cat = 2'd1;
      default:     inside_cat = 2'd2;
    endcase

    repeat_sum = 4'd0;
    repeat (3) begin
      repeat_sum = repeat_sum + 4'd1;
    end
  end

  always_comb begin
    assert(bit_mux_out == (a_i[3:0] & b_i[3:0]));
    assert(repeat_sum  == 4'd3);
    if (nib_i == 4'd0)       assert(inside_cat == 2'd0);
    else if (nib_i <= 4'd7)  assert(inside_cat == 2'd1);
    else                     assert(inside_cat == 2'd2);
  end

  // -------------------------------------------------------------------------
  // 10. Conditional initial (`initial if`), byte-enable RAM writes, & $past
  // -------------------------------------------------------------------------
  reg        f_past_valid;
  reg        init_flag;
  reg [31:0] mem [0:15];
  (* anyconst *) reg [3:0] f_addr;
  reg [31:0] f_data;

  initial f_past_valid = 1'b0;
  initial if (OPT_INIT) init_flag = 1'b0;
  initial f_data = 32'd0;

  always @(posedge clk_i) begin
    f_past_valid <= 1'b1;
    if (!rst_ni) init_flag <= 1'b0;
    else         init_flag <= 1'b1;
  end

  always @(*) begin
    if (!f_past_valid)
      assume(!rst_ni);
    if (!rst_ni)
      assume(mem[f_addr] == f_data);
  end

  always @(posedge clk_i) begin
    if (rst_ni && we_i) begin
      for (int ik = 0; ik < 4; ik++) begin
        if (wstrb_i[ik])
          mem[addr_i][8*ik +: 8] <= wdata_i[8*ik +: 8];
      end
    end
  end

  always @(posedge clk_i) begin
    if (rst_ni && we_i && addr_i == f_addr) begin
      for (int ik = 0; ik < 4; ik++) begin
        if (wstrb_i[ik])
          f_data[8*ik +: 8] <= wdata_i[8*ik +: 8];
      end
    end
  end

  always @(posedge clk_i) begin
    if (!f_past_valid) begin
      assert(!init_flag);
    end else if ($past(!rst_ni)) begin
      assert(!init_flag);
    end
    assert(mem[f_addr] == f_data);
  end

endmodule
