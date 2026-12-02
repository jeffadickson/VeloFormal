use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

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
        let extra = [
            r"J:\dev\veloformal\.tools\oss-cad-suite\bin",
            r"J:\dev\veloformal\.tools\oss-cad-suite\lib",
        ];
        let cur = env.get("PATH").cloned().unwrap_or_default();
        let mut parts: Vec<String> = extra
            .iter()
            .filter(|d| Path::new(d).is_dir())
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

fn run_vf(args: &[String]) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_veloformal");
    let out = Command::new(bin)
        .current_dir(repo_root())
        .envs(enriched_env())
        .args(args)
        .output()
        .expect("failed to execute veloformal");
    let code = out.status.code().unwrap_or(-1);
    (
        code,
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn test_verilog_dir_sby_projects() {
    for sby_rel in ["tests/verilog/counter_prove.sby", "tests/verilog/sync_fifo.sby"] {
        let args = vec!["sby".to_string(), sby_rel.to_string()];
        let (code, stdout, stderr) = run_vf(&args);
        let combined = format!("{stdout}{stderr}");
        assert_eq!(code, 0, "SBY project {sby_rel} failed:\n{combined}");
        assert!(
            combined.contains("PASS"),
            "expected PASS for {sby_rel}, got:\n{combined}"
        );
    }
}

#[test]
fn test_corundum_rx_hash_and_mqnic_ingress() {
    let fe = active_frontend();
    let inc = "tests/acceptance_corpus/rtl/corundum/fpga/common/rtl";
    let rx_hash = format!("{inc}/rx_hash.v");
    let rx_checksum = format!("{inc}/rx_checksum.v");
    let axis_fifo = "examples/39_rust_frontend_interconnect_10/10_axis_cobs_encode/axis_fifo.v";
    let mqnic_ingress = format!("{inc}/mqnic_ingress.v");

    for (top, files) in [
        ("rx_hash", vec![rx_hash.as_str()]),
        (
            "mqnic_ingress",
            vec![
                rx_hash.as_str(),
                axis_fifo,
                rx_checksum.as_str(),
                mqnic_ingress.as_str(),
            ],
        ),
    ] {
        let mut insp_args = vec![
            "inspect".to_string(),
            "--no-formal".to_string(),
            "--frontend".to_string(),
            fe.clone(),
            "--top".to_string(),
            top.to_string(),
            "-I".to_string(),
            inc.to_string(),
        ];
        insp_args.extend(files.iter().map(|s| s.to_string()));
        insp_args.push("--format".to_string());
        insp_args.push("json".to_string());
        let (code, stdout, stderr) = run_vf(&insp_args);
        assert_eq!(code, 0, "inspect {top} [{fe}] failed:\n{stdout}{stderr}");
        let meta: serde_json::Value =
            serde_json::from_str(&stdout).expect("valid inspect json");
        if top == "mqnic_ingress" {
            assert_eq!(meta["inputs"].as_array().map(|a| a.len()), Some(11));
            assert_eq!(meta["outputs"].as_array().map(|a| a.len()), Some(10));
            assert_eq!(meta["registers"].as_array().map(|a| a.len()), Some(67));
            assert_eq!(meta["memories"].as_array().map(|a| a.len()), Some(7));
        }

        let mut btor_args = vec![
            "dump-btor2".to_string(),
            "--no-formal".to_string(),
            "--frontend".to_string(),
            fe.clone(),
            "--top".to_string(),
            top.to_string(),
            "-I".to_string(),
            inc.to_string(),
        ];
        btor_args.extend(files.iter().map(|s| s.to_string()));
        let (bcode, bstdout, bstderr) = run_vf(&btor_args);
        assert_eq!(bcode, 0, "dump-btor2 {top} [{fe}] failed:\n{bstderr}");
        assert!(!bstdout.trim().is_empty(), "empty btor2 for {top}");
    }
}

fn ensure_veer_headers(hdr_dir: &Path) {
    fs::create_dir_all(hdr_dir).expect("create veer header dir");
    let common = "`ifndef RV_COMMON_DEFINES_VH\n`define RV_COMMON_DEFINES_VH\n\
`define RV_XLEN 32\n`define RV_RESET_VEC 32'h0\n`define RV_NMI_VEC 32'h11110000\n\
`define RV_TARGET_DEFAULT 1\n`define RV_BUILD_AXI4 1\n\
`define RV_DATA_ACCESS_ENABLE0 1'b0\n`define RV_DATA_ACCESS_ENABLE1 1'b0\n\
`define RV_DATA_ACCESS_ENABLE2 1'b0\n`define RV_DATA_ACCESS_ENABLE3 1'b0\n\
`define RV_DATA_ACCESS_ENABLE4 1'b0\n`define RV_DATA_ACCESS_ENABLE5 1'b0\n\
`define RV_DATA_ACCESS_ENABLE6 1'b0\n`define RV_DATA_ACCESS_ENABLE7 1'b0\n\
`define RV_DATA_ACCESS_ADDR0 32'h0\n`define RV_DATA_ACCESS_ADDR1 32'h0\n\
`define RV_DATA_ACCESS_ADDR2 32'h0\n`define RV_DATA_ACCESS_ADDR3 32'h0\n\
`define RV_DATA_ACCESS_ADDR4 32'h0\n`define RV_DATA_ACCESS_ADDR5 32'h0\n\
`define RV_DATA_ACCESS_ADDR6 32'h0\n`define RV_DATA_ACCESS_ADDR7 32'h0\n\
`define RV_DATA_ACCESS_MASK0 32'h0\n`define RV_DATA_ACCESS_MASK1 32'h0\n\
`define RV_DATA_ACCESS_MASK2 32'h0\n`define RV_DATA_ACCESS_MASK3 32'h0\n\
`define RV_DATA_ACCESS_MASK4 32'h0\n`define RV_DATA_ACCESS_MASK5 32'h0\n\
`define RV_DATA_ACCESS_MASK6 32'h0\n`define RV_DATA_ACCESS_MASK7 32'h0\n\
`define RV_INST_ACCESS_ENABLE0 1'b0\n`define RV_INST_ACCESS_ENABLE1 1'b0\n\
`define RV_INST_ACCESS_ENABLE2 1'b0\n`define RV_INST_ACCESS_ENABLE3 1'b0\n\
`define RV_INST_ACCESS_ENABLE4 1'b0\n`define RV_INST_ACCESS_ENABLE5 1'b0\n\
`define RV_INST_ACCESS_ENABLE6 1'b0\n`define RV_INST_ACCESS_ENABLE7 1'b0\n\
`define RV_INST_ACCESS_ADDR0 32'h0\n`define RV_INST_ACCESS_ADDR1 32'h0\n\
`define RV_INST_ACCESS_ADDR2 32'h0\n`define RV_INST_ACCESS_ADDR3 32'h0\n\
`define RV_INST_ACCESS_ADDR4 32'h0\n`define RV_INST_ACCESS_ADDR5 32'h0\n\
`define RV_INST_ACCESS_ADDR6 32'h0\n`define RV_INST_ACCESS_ADDR7 32'h0\n\
`define RV_INST_ACCESS_MASK0 32'h0\n`define RV_INST_ACCESS_MASK1 32'h0\n\
`define RV_INST_ACCESS_MASK2 32'h0\n`define RV_INST_ACCESS_MASK3 32'h0\n\
`define RV_INST_ACCESS_MASK4 32'h0\n`define RV_INST_ACCESS_MASK5 32'h0\n\
`define RV_INST_ACCESS_MASK6 32'h0\n`define RV_INST_ACCESS_MASK7 32'h0\n\
`define RV_PIC_TOTAL_INT 8\n`define RV_PIC_TOTAL_INT_PLUS1 9\n`define RV_PIC_BITS 5\n\
`define RV_PIC_INT_WORDS 1\n`define RV_PIC_MEIGWCTRL_OFFSET 12'h400\n\
`define RV_PIC_MEIGWCLR_OFFSET 12'h500\n`define RV_PIC_MEIPL_OFFSET 12'h000\n\
`define RV_PIC_MEIP_OFFSET 12'h1000\n`define RV_PIC_MEIE_OFFSET 12'h2000\n\
`define RV_PIC_MPICCFG_OFFSET 12'h3000\n`define RV_PIC_BASE_ADDR 32'hf00c0000\n\
`define RV_PIC_OFFSET 10'h0\n`define RV_PIC_SIZE 32\n`define RV_PIC_REGION 4'hf\n\
`define RV_ICCM_ENABLE 1\n`define RV_ICCM_BITS 16\n`define RV_ICCM_BANK_BITS 2\n\
`define RV_ICCM_NUM_BANKS 4\n`define RV_ICCM_INDEX_BITS 12\n`define RV_ICCM_DATA_CELL ram_1024x39\n\
`define RV_ICCM_ROWS 1024\n`define RV_ICCM_OFFSET 10'he000000\n`define RV_ICCM_SADR 32'hee000000\n\
`define RV_ICCM_EADR 32'hee00ffff\n`define RV_ICCM_SIZE 64\n`define RV_ICCM_REGION 4'he\n\
`define RV_DCCM_ENABLE 1\n`define RV_DCCM_BITS 16\n`define RV_DCCM_BANK_BITS 3\n\
`define RV_DCCM_NUM_BANKS 8\n`define RV_DCCM_INDEX_BITS 11\n`define RV_DCCM_DATA_CELL ram_2048x39\n\
`define RV_DCCM_ROWS 2048\n`define RV_DCCM_SADR 32'hf0040000\n`define RV_DCCM_EADR 32'hf004ffff\n\
`define RV_DCCM_OFFSET 28'h40000\n`define RV_DCCM_SIZE 64\n`define RV_DCCM_REGION 4'hf\n\
`define RV_DCCM_BYTE_WIDTH 4\n`define RV_DCCM_WIDTH_BITS 2\n`define RV_DCCM_DATA_WIDTH 32\n\
`define RV_DCCM_FDATA_WIDTH 39\n`define RV_DCCM_ECC_WIDTH 7\n`define RV_ICACHE_ENABLE 1\n\
`define RV_ICACHE_SIZE 16\n`define RV_ICACHE_LN_SZ 64\n`define RV_ICACHE_TAG_DEPTH 64\n\
`define RV_ICACHE_TAG_INDEX_LO 6\n`define RV_ICACHE_TAG_INDEX_HI 11\n`define RV_ICACHE_TAG_LO 12\n\
`define RV_ICACHE_TAG_CELL ram_64x21\n`define RV_ICACHE_DATA_CELL ram_256x34\n\
`define RV_ICACHE_DATA_DEPTH 256\n`define RV_ICACHE_DATA_INDEX_LO 4\n`define RV_ICACHE_NUM_WAYS 4\n\
`define RV_ICACHE_NUM_BEATS 8\n`define RV_ICACHE_BEAT_BITS 3\n`define RV_ICACHE_BEAT_ADDR_HI 5\n\
`define RV_ICACHE_BANK_BITS 1\n`define RV_ICACHE_BANKS_WAY 2\n`define RV_ICACHE_TAG_NUM_BYPASS 2\n\
`define RV_ICACHE_TAG_NUM_BYPASS_WIDTH 2\n`define RV_ICACHE_TAG_BYPASS_ENABLE 1\n\
`define RV_ICACHE_DATA_NUM_BYPASS 2\n`define RV_ICACHE_DATA_NUM_BYPASS_WIDTH 2\n\
`define RV_ICACHE_BYPASS_ENABLE 1\n`define RV_ICACHE_WAYPACK 1\n`define RV_ICACHE_2BANKS 1\n\
`define RV_ICACHE_ECC 1\n`define RV_ICACHE_FDATA_WIDTH 71\n`define RV_ICACHE_DATA_WIDTH 64\n\
`define RV_ICACHE_STATUS_BITS 3\n`define RV_ICACHE_SCND_LAST 6\n`define RV_LSU_NUM_NBLOAD 4\n\
`define RV_LSU_NUM_NBLOAD_WIDTH 2\n`define RV_LSU_STBUF_DEPTH 4\n`define RV_DMA_BUF_DEPTH 2\n\
`define RV_BTB_SIZE 32\n`define RV_BTB_ADDR_LO 2\n`define RV_BTB_ADDR_HI 5\n`define RV_BTB_INDEX1_LO 2\n\
`define RV_BTB_INDEX1_HI 5\n`define RV_BTB_INDEX2_LO 6\n`define RV_BTB_INDEX2_HI 9\n\
`define RV_BTB_INDEX3_LO 10\n`define RV_BTB_INDEX3_HI 13\n`define RV_BTB_BTAG_SIZE 9\n\
`define RV_BTB_BTAG_FOLD 1\n`define RV_BTB_ARRAY_DEPTH 16\n`define RV_BTB_FOLD2_INDEX_HASH 0\n\
`define RV_BHT_SIZE 32\n`define RV_BHT_ADDR_LO 2\n`define RV_BHT_ADDR_HI 6\n`define RV_BHT_ARRAY_DEPTH 16\n\
`define RV_BHT_GHR_SIZE 4\n`define RV_BHT_GHR_RANGE 3:0\n`define RV_BHT_GHR_PAD 3'b0\n\
`define RV_BHT_GHR_PAD2 fghr[0], 2'b0\n`define RV_BHT_HASH_STRING {ghr[3:1], ghr[0] ^ hashin[3], hashin[2]}\n\
`define RV_BTB_RANGE 4\n`define RV_RET_STACK_SIZE 4\n`define RV_NUMIREGS 32\n`define RV_BUS_PRTY_DEFAULT 2'h3\n\
`define RV_LSU_BUS_TAG 3\n`define RV_IFU_BUS_TAG 3\n`define RV_DMA_BUS_TAG 1\n`define RV_SB_BUS_TAG 1\n\
`define RV_LSU_BUS_ID 1\n`define RV_IFU_BUS_ID 1\n`define RV_DMA_BUS_ID 1\n`define RV_SB_BUS_ID 1\n\
`define RV_LSU_BUS_PRTY 2\n`define RV_IFU_BUS_PRTY 2\n`define RV_DMA_BUS_PRTY 2\n`define RV_SB_BUS_PRTY 2\n\
`define RV_EXT_ADDRWIDTH 32\n`define RV_EXT_DATAWIDTH 64\n`define RV_LDERR_ROLLBACK 1\n`define RV_STERR_ROLLBACK 0\n\
`define RV_ASSERT_ON 0\n`define RV_NO_SECONDARY_ALU 0\n`define RV_FAST_INTERRUPT_REDIRECT 1\n`define RV_TIMER_LEGAL_EN 1\n\
`define RV_BITMANIP_ZBA 1\n`define RV_BITMANIP_ZBB 1\n`define RV_BITMANIP_ZBC 1\n`define RV_BITMANIP_ZBE 0\n\
`define RV_BITMANIP_ZBF 0\n`define RV_BITMANIP_ZBP 0\n`define RV_BITMANIP_ZBR 0\n`define RV_BITMANIP_ZBS 1\n\
`define RV_DIV_NEW 1\n`define RV_DIV_BIT 4\n`define RV_CONFIG_KEY 32'hdeadbeef\n\
`define RV_EXTERNAL_DATA 32'hc0580000\n`define RV_EXTERNAL_DATA_1 32'h00000000\n`define RV_EXTERNAL_PROG 32'hb0000000\n\
`define RV_SERIALIO 32'hd0580000\n`define RV_DEBUG_SB_MEM 32'hb0580000\n\
`define RV_UNUSED_REGION0 32'h00000000\n`define RV_UNUSED_REGION1 32'h10000000\n\
`define RV_UNUSED_REGION2 32'h20000000\n`define RV_UNUSED_REGION3 32'h30000000\n\
`define RV_UNUSED_REGION4 32'h40000000\n`define RV_UNUSED_REGION5 32'h50000000\n\
`define RV_UNUSED_REGION6 32'h60000000\n`define RV_UNUSED_REGION7 32'h70000000\n\
`define RV_UNUSED_REGION9 32'h90000000\n`define RV_PIC_2CYCLE 0\n`define REGWIDTH 32\n`define DATAWIDTH 64\n\
`define TEC_RV_ICG clockhdr\n`endif\n";
    fs::write(hdr_dir.join("common_defines.vh"), common).expect("write common_defines.vh");

    let el2_pdef = r#"`include "common_defines.vh"
typedef struct packed {
  bit ASSERT_ON;
  int BTB_ADDR_HI; int BTB_ADDR_LO; int BTB_ARRAY_DEPTH; int BTB_BTAG_FOLD;
  int BTB_BTAG_SIZE; int BTB_ENABLE; int BTB_FOLD2_INDEX_HASH; int BTB_INDEX1_HI;
  int BTB_INDEX1_LO; int BTB_INDEX2_HI; int BTB_INDEX2_LO; int BTB_INDEX3_HI;
  int BTB_INDEX3_LO; int BTB_SIZE; int BTB_TOFFSET_SIZE; bit BTB_FULLYA; int BHT_ADDR_HI;
  int BHT_ADDR_LO; int BHT_ARRAY_DEPTH; int BHT_GHR_HASH_1; int BHT_GHR_SIZE;
  int BHT_SIZE; bit BITMANIP_ZBA; bit BITMANIP_ZBB; bit BITMANIP_ZBC;
  bit BITMANIP_ZBE; bit BITMANIP_ZBF; bit BITMANIP_ZBP; bit BITMANIP_ZBR;
  bit BITMANIP_ZBS; bit BUILD_AHB_LITE; bit BUILD_AXI4; bit BUILD_AXI_NATIVE; int BUS_PRTY_DEFAULT;
  int DATA_ACCESS_ADDR0; int DATA_ACCESS_ADDR1; int DATA_ACCESS_ADDR2; int DATA_ACCESS_ADDR3;
  int DATA_ACCESS_ADDR4; int DATA_ACCESS_ADDR5; int DATA_ACCESS_ADDR6; int DATA_ACCESS_ADDR7;
  bit DATA_ACCESS_ENABLE0; bit DATA_ACCESS_ENABLE1; bit DATA_ACCESS_ENABLE2; bit DATA_ACCESS_ENABLE3;
  bit DATA_ACCESS_ENABLE4; bit DATA_ACCESS_ENABLE5; bit DATA_ACCESS_ENABLE6; bit DATA_ACCESS_ENABLE7;
  int DATA_ACCESS_MASK0; int DATA_ACCESS_MASK1; int DATA_ACCESS_MASK2; int DATA_ACCESS_MASK3;
  int DATA_ACCESS_MASK4; int DATA_ACCESS_MASK5; int DATA_ACCESS_MASK6; int DATA_ACCESS_MASK7;
  int DCCM_BANK_BITS; int DCCM_BITS; int DCCM_BYTE_WIDTH; int DCCM_DATA_WIDTH;
  bit [31:0] DCCM_EADR; int DCCM_ECC_WIDTH; bit DCCM_ENABLE; int DCCM_FDATA_WIDTH;
  int DCCM_INDEX_BITS; int DCCM_NUM_BANKS; int DCCM_OFFSET; int DCCM_REGION;
  int DCCM_ROWS; bit [31:0] DCCM_SADR; int DCCM_SIZE; int DCCM_WIDTH_BITS;
  int DIV_BIT; bit DIV_NEW; int DMA_BUF_DEPTH; int DMA_BUS_ID; int DMA_BUS_PRTY;
  int DMA_BUS_TAG; int EXT_ADDRWIDTH; int EXT_DATAWIDTH; bit FAST_INTERRUPT_REDIRECT;
  bit FPGA_OPTIMIZE; bit ICACHE_2BANKS; int ICACHE_BANK_BITS; int ICACHE_BANK_HI; int ICACHE_BANK_LO; int ICACHE_BANKS_WAY;
  int ICACHE_BANK_WIDTH; int ICACHE_BEAT_ADDR_HI; int ICACHE_BEAT_BITS; bit ICACHE_BYPASS_ENABLE;
  int ICACHE_DATA_DEPTH; int ICACHE_DATA_INDEX_LO; int ICACHE_DATA_WIDTH; bit ICACHE_ECC;
  bit ICACHE_ENABLE; int ICACHE_FDATA_WIDTH; int ICACHE_INDEX_HI; int ICACHE_LN_SZ;
  int ICACHE_NUM_BEATS; int ICACHE_NUM_BYPASS; int ICACHE_NUM_BYPASS_WIDTH; int ICACHE_NUM_WAYS; bit ICACHE_ONLY;
  int ICACHE_SCND_LAST; int ICACHE_SIZE; int ICACHE_STATUS_BITS; bit ICACHE_TAG_BYPASS_ENABLE;
  int ICACHE_TAG_DEPTH; int ICACHE_TAG_INDEX_LO; int ICACHE_TAG_LO; int ICACHE_TAG_NUM_BYPASS;
  int ICACHE_TAG_NUM_BYPASS_WIDTH; bit ICACHE_WAYPACK; int ICCM_BANK_BITS; int ICCM_BANK_HI; int ICCM_BANK_INDEX_LO; int ICCM_BITS;
  bit [31:0] ICCM_EADR; int ICCM_ECC_WIDTH; bit ICCM_ENABLE; bit ICCM_ICACHE; int ICCM_INDEX_BITS; int ICCM_NUM_BANKS;
  int ICCM_OFFSET; bit ICCM_ONLY; int ICCM_REGION; int ICCM_ROWS; bit [31:0] ICCM_SADR; int ICCM_SIZE;
  int IFU_BUS_ID; int IFU_BUS_PRTY; int IFU_BUS_TAG;
  int INST_ACCESS_ADDR0; int INST_ACCESS_ADDR1; int INST_ACCESS_ADDR2; int INST_ACCESS_ADDR3;
  int INST_ACCESS_ADDR4; int INST_ACCESS_ADDR5; int INST_ACCESS_ADDR6; int INST_ACCESS_ADDR7;
  bit INST_ACCESS_ENABLE0; bit INST_ACCESS_ENABLE1; bit INST_ACCESS_ENABLE2; bit INST_ACCESS_ENABLE3;
  bit INST_ACCESS_ENABLE4; bit INST_ACCESS_ENABLE5; bit INST_ACCESS_ENABLE6; bit INST_ACCESS_ENABLE7;
  int INST_ACCESS_MASK0; int INST_ACCESS_MASK1; int INST_ACCESS_MASK2; int INST_ACCESS_MASK3;
  int INST_ACCESS_MASK4; int INST_ACCESS_MASK5; int INST_ACCESS_MASK6; int INST_ACCESS_MASK7;
  bit LDERR_ROLLBACK; bit LOAD_TO_USE_PLUS1; int LOCKSTEP_DELAY; int LSU_BUS_ID; int LSU_BUS_PRTY;
  int LSU_BUS_TAG; int LSU_NUM_NBLOAD; int LSU_NUM_NBLOAD_WIDTH; int LSU_SB_BITS; int LSU_STBUF_DEPTH;
  bit MCYCLE_STOP_MPC_DEBUG_HALT;
  bit NO_ICCM_NO_ICACHE; bit NO_SECONDARY_ALU; bit PIC_2CYCLE; bit [31:0] PIC_BASE_ADDR;
  int PIC_BITS; int PIC_INT_WORDS; int PIC_MEIE_COUNT; int PIC_MEIE_MASK;
  int PIC_MEIE_OFFSET; int PIC_MEIGWCLR_COUNT; int PIC_MEIGWCLR_MASK; int PIC_MEIGWCLR_OFFSET;
  int PIC_MEIGWCTRL_COUNT; int PIC_MEIGWCTRL_MASK; int PIC_MEIGWCTRL_OFFSET;
  int PIC_MEIP_COUNT; int PIC_MEIP_MASK; int PIC_MEIP_OFFSET; int PIC_MEIPL_COUNT;
  int PIC_MEIPL_MASK; int PIC_MEIPL_OFFSET; int PIC_MPICCFG_COUNT; int PIC_MPICCFG_MASK;
  int PIC_MPICCFG_OFFSET; int PIC_OFFSET; int PIC_REGION; int PIC_SIZE;
  int PIC_TOTAL_INT; int PIC_TOTAL_INT_PLUS1; int PMP_ENTRIES; int RET_STACK_SIZE;
  int SB_BUS_ID; int SB_BUS_PRTY; int SB_BUS_TAG; bit STERR_ROLLBACK;
  bit TIMER_LEGAL_EN; bit USER_EC_SUPPORTED; int XLEN;
} el2_param_t;
"#;
    fs::write(hdr_dir.join("el2_pdef.vh"), el2_pdef).expect("write el2_pdef.vh");

    let el2_param = r#"`include "common_defines.vh"
parameter el2_param_t pt = '{
  ASSERT_ON: 1'b0,
  BTB_ADDR_HI: 5, BTB_ADDR_LO: 2, BTB_ARRAY_DEPTH: 16, BTB_BTAG_FOLD: 1, BTB_BTAG_SIZE: 9,
  BTB_ENABLE: 1, BTB_FOLD2_INDEX_HASH: 0, BTB_FULLYA: 0, BTB_INDEX1_HI: 5, BTB_INDEX1_LO: 2,
  BTB_INDEX2_HI: 9, BTB_INDEX2_LO: 6, BTB_INDEX3_HI: 13, BTB_INDEX3_LO: 10,
  BTB_SIZE: 32, BTB_TOFFSET_SIZE: 12,
  BHT_ADDR_HI: 6, BHT_ADDR_LO: 2, BHT_ARRAY_DEPTH: 16, BHT_GHR_HASH_1: 0, BHT_GHR_SIZE: 4, BHT_SIZE: 32,
  BITMANIP_ZBA: 1, BITMANIP_ZBB: 1, BITMANIP_ZBC: 1, BITMANIP_ZBE: 0, BITMANIP_ZBF: 0,
  BITMANIP_ZBP: 0, BITMANIP_ZBR: 0, BITMANIP_ZBS: 1,
  BUILD_AHB_LITE: 0, BUILD_AXI4: 1, BUILD_AXI_NATIVE: 1, BUS_PRTY_DEFAULT: 3,
  DATA_ACCESS_ADDR0: 0, DATA_ACCESS_ADDR1: 0, DATA_ACCESS_ADDR2: 0, DATA_ACCESS_ADDR3: 0,
  DATA_ACCESS_ADDR4: 0, DATA_ACCESS_ADDR5: 0, DATA_ACCESS_ADDR6: 0, DATA_ACCESS_ADDR7: 0,
  DATA_ACCESS_ENABLE0: 0, DATA_ACCESS_ENABLE1: 0, DATA_ACCESS_ENABLE2: 0, DATA_ACCESS_ENABLE3: 0,
  DATA_ACCESS_ENABLE4: 0, DATA_ACCESS_ENABLE5: 0, DATA_ACCESS_ENABLE6: 0, DATA_ACCESS_ENABLE7: 0,
  DATA_ACCESS_MASK0: 0, DATA_ACCESS_MASK1: 0, DATA_ACCESS_MASK2: 0, DATA_ACCESS_MASK3: 0,
  DATA_ACCESS_MASK4: 0, DATA_ACCESS_MASK5: 0, DATA_ACCESS_MASK6: 0, DATA_ACCESS_MASK7: 0,
  DCCM_BANK_BITS: 3, DCCM_BITS: 16, DCCM_BYTE_WIDTH: 4, DCCM_DATA_WIDTH: 32, DCCM_EADR: 32'hf004ffff,
  DCCM_ECC_WIDTH: 7, DCCM_ENABLE: 1, DCCM_FDATA_WIDTH: 39, DCCM_INDEX_BITS: 11, DCCM_NUM_BANKS: 8,
  DCCM_OFFSET: 28'h40000, DCCM_REGION: 15, DCCM_ROWS: 2048, DCCM_SADR: 32'hf0040000, DCCM_SIZE: 64, DCCM_WIDTH_BITS: 2,
  DIV_BIT: 4, DIV_NEW: 1, DMA_BUF_DEPTH: 2, DMA_BUS_ID: 1, DMA_BUS_PRTY: 2, DMA_BUS_TAG: 1,
  EXT_ADDRWIDTH: 32, EXT_DATAWIDTH: 64, FAST_INTERRUPT_REDIRECT: 1, FPGA_OPTIMIZE: 1,
  ICACHE_2BANKS: 1, ICACHE_BANK_BITS: 1, ICACHE_BANK_HI: 3, ICACHE_BANK_LO: 2, ICACHE_BANKS_WAY: 2, ICACHE_BANK_WIDTH: 8,
  ICACHE_BEAT_ADDR_HI: 5, ICACHE_BEAT_BITS: 3, ICACHE_BYPASS_ENABLE: 1, ICACHE_DATA_DEPTH: 256,
  ICACHE_DATA_INDEX_LO: 4, ICACHE_DATA_WIDTH: 64, ICACHE_ECC: 1, ICACHE_ENABLE: 1, ICACHE_FDATA_WIDTH: 71,
  ICACHE_INDEX_HI: 11, ICACHE_LN_SZ: 64, ICACHE_NUM_BEATS: 8, ICACHE_NUM_BYPASS: 2, ICACHE_NUM_BYPASS_WIDTH: 2,
  ICACHE_NUM_WAYS: 4, ICACHE_ONLY: 0, ICACHE_SCND_LAST: 6, ICACHE_SIZE: 16, ICACHE_STATUS_BITS: 3,
  ICACHE_TAG_BYPASS_ENABLE: 1, ICACHE_TAG_DEPTH: 64, ICACHE_TAG_INDEX_LO: 6, ICACHE_TAG_LO: 12,
  ICACHE_TAG_NUM_BYPASS: 2, ICACHE_TAG_NUM_BYPASS_WIDTH: 2, ICACHE_WAYPACK: 1,
  ICCM_BANK_BITS: 2, ICCM_BANK_HI: 3, ICCM_BANK_INDEX_LO: 4, ICCM_BITS: 16, ICCM_EADR: 32'hee00ffff, ICCM_ECC_WIDTH: 7, ICCM_ENABLE: 1, ICCM_ICACHE: 1, ICCM_INDEX_BITS: 12,
  ICCM_NUM_BANKS: 4, ICCM_OFFSET: 28'he000000, ICCM_ONLY: 0, ICCM_REGION: 14, ICCM_ROWS: 1024, ICCM_SADR: 32'hee000000, ICCM_SIZE: 64,
  IFU_BUS_ID: 1, IFU_BUS_PRTY: 2, IFU_BUS_TAG: 3,
  INST_ACCESS_ADDR0: 0, INST_ACCESS_ADDR1: 0, INST_ACCESS_ADDR2: 0, INST_ACCESS_ADDR3: 0,
  INST_ACCESS_ADDR4: 0, INST_ACCESS_ADDR5: 0, INST_ACCESS_ADDR6: 0, INST_ACCESS_ADDR7: 0,
  INST_ACCESS_ENABLE0: 0, INST_ACCESS_ENABLE1: 0, INST_ACCESS_ENABLE2: 0, INST_ACCESS_ENABLE3: 0,
  INST_ACCESS_ENABLE4: 0, INST_ACCESS_ENABLE5: 0, INST_ACCESS_ENABLE6: 0, INST_ACCESS_ENABLE7: 0,
  INST_ACCESS_MASK0: 0, INST_ACCESS_MASK1: 0, INST_ACCESS_MASK2: 0, INST_ACCESS_MASK3: 0,
  INST_ACCESS_MASK4: 0, INST_ACCESS_MASK5: 0, INST_ACCESS_MASK6: 0, INST_ACCESS_MASK7: 0,
  LDERR_ROLLBACK: 1, LOAD_TO_USE_PLUS1: 0, LOCKSTEP_DELAY: 0,
  LSU_BUS_ID: 1, LSU_BUS_PRTY: 2, LSU_BUS_TAG: 3, LSU_NUM_NBLOAD: 4, LSU_NUM_NBLOAD_WIDTH: 2, LSU_SB_BITS: 16, LSU_STBUF_DEPTH: 4,
  MCYCLE_STOP_MPC_DEBUG_HALT: 0, NO_ICCM_NO_ICACHE: 0, NO_SECONDARY_ALU: 0, PIC_2CYCLE: 0, PIC_BASE_ADDR: 32'hf00c0000,
  PIC_BITS: 5, PIC_INT_WORDS: 1, PIC_MEIE_COUNT: 8, PIC_MEIE_MASK: 0, PIC_MEIE_OFFSET: 12'h2000,
  PIC_MEIGWCLR_COUNT: 8, PIC_MEIGWCLR_MASK: 0, PIC_MEIGWCLR_OFFSET: 12'h500,
  PIC_MEIGWCTRL_COUNT: 8, PIC_MEIGWCTRL_MASK: 0, PIC_MEIGWCTRL_OFFSET: 12'h400,
  PIC_MEIP_COUNT: 1, PIC_MEIP_MASK: 0, PIC_MEIP_OFFSET: 12'h1000,
  PIC_MEIPL_COUNT: 8, PIC_MEIPL_MASK: 0, PIC_MEIPL_OFFSET: 12'h000,
  PIC_MPICCFG_COUNT: 1, PIC_MPICCFG_MASK: 0, PIC_MPICCFG_OFFSET: 12'h3000,
  PIC_OFFSET: 0, PIC_REGION: 15, PIC_SIZE: 32, PIC_TOTAL_INT: 8, PIC_TOTAL_INT_PLUS1: 9,
  PMP_ENTRIES: 16, RET_STACK_SIZE: 4, SB_BUS_ID: 1, SB_BUS_PRTY: 2, SB_BUS_TAG: 1,
  STERR_ROLLBACK: 0, TIMER_LEGAL_EN: 1, USER_EC_SUPPORTED: 0, XLEN: 32
}
"#;
    fs::write(hdr_dir.join("el2_param.vh"), el2_param).expect("write el2_param.vh");

    fs::write(
        hdr_dir.join("el2_assert.sv"),
        "`ifndef ASSERT_STATIC_IN_PACKAGE\n`define ASSERT_STATIC_IN_PACKAGE(__n, __p)\n`endif\n\
`ifndef RV_ASSERT_STATIC\n`define RV_ASSERT_STATIC(__p)\n`endif\n\
`ifndef ASSERT_IF\n`define ASSERT_IF(__n, __c, __p)\n`endif\n",
    )
    .expect("write el2_assert.sv");
    fs::write(hdr_dir.join("pic_map_auto.svh"), "").expect("write pic_map_auto.svh");
    fs::write(hdr_dir.join("timescale.sv"), "`timescale 1ns/1ps\n").expect("write timescale.sv");

    let skip: HashSet<&str> = [
        "RV_COMMON_DEFINES_VH",
        "RV_BHT_GHR_RANGE",
        "RV_BHT_GHR_PAD",
        "RV_BHT_GHR_PAD2",
        "RV_BHT_HASH_STRING",
        "RV_BTB_RANGE",
        "RV_ICCM_ENABLE",
        "RV_DCCM_ENABLE",
        "RV_DCCM_REGION",
        "RV_PIC_REGION",
        "RV_ICCM_REGION",
        "RV_ICCM_DATA_CELL",
        "RV_DCCM_DATA_CELL",
        "RV_ICACHE_TAG_CELL",
        "RV_ICACHE_DATA_CELL",
    ]
    .into_iter()
    .collect();
    let mut g = String::from("`include \"common_defines.vh\"\n");
    for line in common.lines() {
        if let Some(rest) = line.strip_prefix("`define ") {
            let mut it = rest.split_whitespace();
            if let (Some(full), Some(_val)) = (it.next(), it.next()) {
                if !skip.contains(full) {
                    if let Some(short) = full.strip_prefix("RV_") {
                        g.push_str(&format!("localparam {short} = `{full};\n"));
                    }
                }
            }
        }
    }
    g.push_str("localparam LSU_SB_BITS = `RV_DCCM_BITS;\n");
    g.push_str("localparam ICACHE_IC_DEPTH = `RV_ICACHE_DATA_DEPTH;\n");
    g.push_str("localparam ICACHE_TAG_HIGH = 12;\n");
    g.push_str("localparam ICACHE_TAG_LOW = 6;\n");
    g.push_str("localparam DEC_INSTBUF_DEPTH = 4;\n");
    g.push_str("localparam ICCM_BANK_HI = 4;\n");
    fs::write(hdr_dir.join("global.h"), g).expect("write global.h");
}

fn scan_module_decls(dir: &Path, mod_map: &mut BTreeMap<String, PathBuf>, overwrite: bool) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            scan_module_decls(&p, mod_map, overwrite);
        } else if matches!(p.extension().and_then(|s| s.to_str()), Some("v" | "sv")) {
            let fn_str = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if fn_str.contains("config_pkg")
                || fn_str.contains("rtl_cfg_pkg")
                || fn_str.ends_with("_pkg.sv")
            {
                continue;
            }
            if let Ok(txt) = fs::read_to_string(&p) {
                for line in txt.lines() {
                    let t = line.trim_start();
                    if let Some(rest) = t.strip_prefix("module") {
                        if rest.starts_with(char::is_whitespace) {
                            let mut r = rest.trim_start();
                            if let Some(x) = r.strip_prefix("automatic").or_else(|| r.strip_prefix("static")) {
                                if x.starts_with(char::is_whitespace) {
                                    r = x.trim_start();
                                }
                            }
                            let name: String = r
                                .chars()
                                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                                .collect();
                            if !name.is_empty() {
                                if overwrite {
                                    mod_map.insert(name, p.clone());
                                } else {
                                    mod_map.entry(name).or_insert_with(|| p.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn collect_deps(
    target: &Path,
    mod_map: &BTreeMap<String, PathBuf>,
    fallback: &BTreeMap<String, PathBuf>,
    visited: &mut Vec<PathBuf>,
) {
    if visited.iter().any(|p| p == target) {
        return;
    }
    visited.push(target.to_path_buf());
    let Ok(txt) = fs::read_to_string(target) else {
        return;
    };
    let mut tokens: HashSet<&str> = HashSet::new();
    for tok in txt.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if !tok.is_empty() {
            tokens.insert(tok);
        }
    }
    for (m, fp) in mod_map {
        if tokens.contains(m.as_str()) && fp != target && fp.is_file() {
            collect_deps(fp, mod_map, fallback, visited);
        }
    }
    for (m, fp) in fallback {
        if !mod_map.contains_key(m) && tokens.contains(m.as_str()) && fp != target && fp.is_file() {
            collect_deps(fp, mod_map, fallback, visited);
        }
    }
}

#[test]
fn test_acceptance_corpus_manifest_400() {
    let root = repo_root();
    let fe = active_frontend();
    let rtl_root = root.join("tests/acceptance_corpus/rtl");
    let hdr_dir = std::env::temp_dir().join("vf_acceptance_corpus_test");
    ensure_veer_headers(&hdr_dir);

    let manifest = fs::read_to_string(root.join("tests/acceptance_corpus/manifest_400.tsv"))
        .expect("read manifest_400.tsv");
    let mut rows: Vec<(usize, String, String, String)> = Vec::new();
    for (i, line) in manifest.lines().enumerate() {
        if i == 0 || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 4, "bad manifest line: {line}");
        rows.push((
            cols[0].parse().expect("idx"),
            cols[1].to_string(),
            cols[2].to_string(),
            cols[3].to_string(),
        ));
    }
    assert_eq!(rows.len(), 400, "expected 400 rows in manifest_400.tsv");

    // Global cross-repo module fallbacks
    let mut fallback: BTreeMap<String, PathBuf> = BTreeMap::new();
    for (m, rel) in [
        ("cdc_2phase_src", "tests/acceptance_corpus/rtl/cv32e40p/rtl/vendor/pulp_platform_common_cells/src/cdc_2phase.sv"),
        ("cdc_2phase_dst", "tests/acceptance_corpus/rtl/cv32e40p/rtl/vendor/pulp_platform_common_cells/src/cdc_2phase.sv"),
        ("arbiter", "tests/acceptance_corpus/rtl/verilog-wishbone/rtl/arbiter.v"),
        ("priority_encoder", "tests/acceptance_corpus/rtl/verilog-wishbone/rtl/priority_encoder.v"),
        ("lfsr", "examples/32_forencich_silicon_suite/05_eth_fcs/lfsr.v"),
        ("abs_mpy", "examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/abs_mpy.v"),
        ("axis_register", "examples/29_crypto_streaming_and_sby_benchmarks/01_verilog_axis/axis_register.v"),
        ("axis_fifo", "examples/39_rust_frontend_interconnect_10/10_axis_cobs_encode/axis_fifo.v"),
        ("axis_demux", "examples/32_forencich_silicon_suite/02_axis_demux_and_cobs/axis_demux.v"),
        ("fwb_slave", "examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/fwb_slave.v"),
        ("fwb_master", "examples/26_questa_formal_and_risc_cpus/05_zipcpu_risc_cpu/fwb_master.v"),
    ] {
        fallback.insert(m.to_string(), root.join(rel));
    }
    for sub in [
        "cva6/vendor/pulp-platform/common_cells/src",
        "cv32e40p/rtl/vendor/pulp_platform_common_cells/src",
        "cvfpu/src",
        "Cores-VeeR-EH1/design/lib",
    ] {
        scan_module_decls(&rtl_root.join(sub), &mut fallback, false);
    }

    let mut repo_mods: BTreeMap<String, BTreeMap<String, PathBuf>> = BTreeMap::new();
    for (_, repo, _, path) in &rows {
        if repo_mods.contains_key(repo) {
            continue;
        }
        let p = root.join(path);
        let rel = p.strip_prefix(&rtl_root).unwrap();
        let top_dir = rel.components().next().unwrap().as_os_str();
        let mut mmap = BTreeMap::new();
        scan_module_decls(&rtl_root.join(top_dir), &mut mmap, true);
        repo_mods.insert(repo.clone(), mmap);
    }

    let shared_pulp_incs = vec![
        rtl_root.join("cva6/vendor/pulp-platform/common_cells/include"),
        rtl_root.join("apb/include"),
        rtl_root.join("register_interface/include"),
        rtl_root.join("cva6/vendor/pulp-platform/axi/include"),
        rtl_root.join("cva6/vendor/pulp-platform/obi/include"),
    ];
    let bsg_defaults: HashMap<&str, &str> = [
        ("width_p", "8"), ("data_width_p", "8"), ("els_p", "4"), ("lg_els_p", "2"),
        ("channels_p", "2"), ("num_in_p", "4"), ("num_out_p", "4"), ("harden_p", "0"),
        ("x_cord_width_p", "2"), ("y_cord_width_p", "2"), ("addr_width_p", "4"),
        ("flit_width_p", "8"), ("len_width_p", "4"), ("in_width_p", "8"), ("out_width_p", "8"),
        ("stages_p", "2"), ("banks_p", "2"), ("ways_p", "2"), ("sets_p", "4"),
        ("block_size_in_words_p", "4"), ("max_tokens_p", "4"), ("lg_max_tokens_p", "2"),
    ]
    .into_iter()
    .collect();

    let queue = Arc::new(Mutex::new(rows));
    let pass_by_repo: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));
    let total_by_repo: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));
    let bin = env!("CARGO_BIN_EXE_veloformal");
    let env_vec = enriched_env();

    let workers = 8usize;
    let mut handles = Vec::new();
    for _ in 0..workers {
        let q = Arc::clone(&queue);
        let pmap = Arc::clone(&pass_by_repo);
        let tmap = Arc::clone(&total_by_repo);
        let root_c = root.clone();
        let rtl_c = rtl_root.clone();
        let hdr_c = hdr_dir.clone();
        let fe_c = fe.clone();
        let rmods_c = repo_mods.clone();
        let fb_c = fallback.clone();
        let pulp_incs_c = shared_pulp_incs.clone();
        let bsg_c: HashMap<String, String> = bsg_defaults
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let env_c = env_vec.clone();
        let bin_s = bin.to_string();

        handles.push(thread::spawn(move || loop {
            let item = {
                let mut g = q.lock().unwrap();
                g.pop()
            };
            let Some((_idx, repo, mut module, path_str)) = item else {
                break;
            };
            {
                let mut tg = tmap.lock().unwrap();
                *tg.entry(repo.clone()).or_insert(0) += 1;
            }
            let target_path = root_c.join(&path_str);
            let txt = fs::read_to_string(&target_path).unwrap_or_default();
            if module.ends_with('_') {
                let cand = module.trim_end_matches('_');
                if txt.lines().any(|l| {
                    let s = l.trim_start();
                    s.starts_with(&format!("module {cand}"))
                }) {
                    module = cand.to_string();
                }
            }

            let mut pkgs: Vec<PathBuf> = Vec::new();
            let mut incs: Vec<PathBuf> = Vec::new();
            let mut defines: Vec<String> = Vec::new();
            match repo.as_str() {
                "openhwgroup/cva6" => {
                    for p in [
                        "cva6/vendor/pulp-platform/common_cells/src/cf_math_pkg.sv",
                        "cva6/vendor/pulp-platform/common_cells/src/cb_filter_pkg.sv",
                        "cva6/vendor/pulp-platform/common_cells/src/ecc_pkg.sv",
                        "cva6/vendor/pulp-platform/axi/src/axi_pkg.sv",
                        "cva6/vendor/pulp-platform/obi/src/obi_pkg.sv",
                        "cva6/core/include/config_pkg.sv",
                        "cva6/core/include/build_config_pkg.sv",
                        "cva6/config/target/cv64a6_openpiton/rtl_cfg_pkg.sv",
                        "cva6/core/include/riscv_pkg.sv",
                        "cva6/core/include/ariane_pkg.sv",
                        "cva6/core/include/wt_cache_pkg.sv",
                        "cva6/core/include/aes_pkg.sv",
                        "cva6/core/include/triggers_pkg.sv",
                        "cva6/core/include/instr_tracer_pkg.sv",
                        "cva6/core/include/dummy_l15_pkg.sv",
                        "cva6/core/cvxif_example/include/cvxif_instr_pkg.sv",
                        "cva6/corev_apu/instr_tracing/ITI/include/iti_pkg.sv",
                        "cva6/corev_apu/instr_tracing/rv_encapsulator-main/src/include/encap_pkg.sv",
                        "cva6/corev_apu/instr_tracing/rv_tracer-main/include/te_pkg.sv",
                    ] {
                        pkgs.push(rtl_c.join(p));
                    }
                    for d in [
                        "cva6/core/include",
                        "cva6/common/local/util",
                        "cva6/core/cvxif_example/include",
                        "cva6/corev_apu/instr_tracing/ITI/include",
                        "cva6/corev_apu/fpga/src",
                        "cva6/config/target/cv64a6_openpiton",
                    ] {
                        incs.push(rtl_c.join(d));
                    }
                    incs.extend(pulp_incs_c.clone());
                    defines.push("SYNTHESIS".to_string());
                }
                "openhwgroup/cv32e40p" => {
                    for p in [
                        "cv32e40p/scripts/lint/config_1p_1f_1z_0lat_0c/cv32e40p_config_pkg.sv",
                        "cv32e40p/rtl/vendor/pulp_platform_common_cells/src/cf_math_pkg.sv",
                        "cv32e40p/rtl/vendor/pulp_platform_common_cells/src/cb_filter_pkg.sv",
                        "cv32e40p/rtl/vendor/pulp_platform_common_cells/src/ecc_pkg.sv",
                        "cv32e40p/rtl/vendor/pulp_platform_fpnew/src/fpnew_pkg.sv",
                        "cv32e40p/rtl/include/cv32e40p_pkg.sv",
                        "cv32e40p/rtl/include/cv32e40p_apu_core_pkg.sv",
                        "cv32e40p/rtl/include/cv32e40p_fpu_pkg.sv",
                        "cv32e40p/bhv/include/cv32e40p_rvfi_pkg.sv",
                        "cv32e40p/bhv/include/cv32e40p_tracer_pkg.sv",
                    ] {
                        pkgs.push(rtl_c.join(p));
                    }
                    for d in [
                        "cv32e40p/rtl/include",
                        "cv32e40p/bhv",
                        "cv32e40p/bhv/include",
                        "cv32e40p/rtl/vendor/pulp_platform_common_cells/include",
                        "cv32e40p/rtl/vendor/pulp_platform_fpnew/src",
                    ] {
                        incs.push(rtl_c.join(d));
                    }
                    defines.push("SYNTHESIS".to_string());
                }
                "openhwgroup/cvfpu" => {
                    pkgs.push(rtl_c.join("cva6/vendor/pulp-platform/common_cells/src/cf_math_pkg.sv"));
                    pkgs.push(rtl_c.join("cvfpu/src/fpnew_pkg.sv"));
                    incs.push(rtl_c.join("cvfpu/src"));
                    incs.extend(pulp_incs_c.clone());
                    defines.push("SYNTHESIS".to_string());
                }
                "pulp-platform/apb" => {
                    pkgs.push(rtl_c.join("apb/src/apb_pkg.sv"));
                    incs.push(rtl_c.join("apb/src"));
                    incs.extend(pulp_incs_c.clone());
                    defines.push("SYNTHESIS".to_string());
                }
                "pulp-platform/register_interface" => {
                    pkgs.push(rtl_c.join("register_interface/src/test/test_regs_reg_pkg.sv"));
                    incs.push(rtl_c.join("register_interface/src"));
                    incs.push(rtl_c.join("register_interface/src/test"));
                    incs.extend(pulp_incs_c.clone());
                    defines.push("SYNTHESIS".to_string());
                }
                "bespoke-silicon-group/basejump_stl" => {
                    for p in [
                        "basejump_stl/bsg_noc/bsg_noc_pkg.sv",
                        "basejump_stl/bsg_noc/bsg_mesh_router_pkg.sv",
                        "basejump_stl/bsg_noc/bsg_wormhole_router_pkg.sv",
                        "basejump_stl/bsg_axi/bsg_axi_pkg.sv",
                        "basejump_stl/bsg_cache/bsg_cache_pkg.sv",
                        "basejump_stl/bsg_cache/bsg_cache_non_blocking_pkg.sv",
                        "basejump_stl/bsg_dmc/bsg_dmc_pkg.sv",
                        "basejump_stl/bsg_link/bsg_link_pkg.sv",
                        "basejump_stl/bsg_tag/bsg_tag_pkg.sv",
                        "basejump_stl/bsg_legacy/bsg_fsb/bsg_fsb_pkg.v",
                        "basejump_stl/bsg_test/bsg_dramsim3_pkg.sv",
                    ] {
                        pkgs.push(rtl_c.join(p));
                    }
                    for d in [
                        "basejump_stl/bsg_misc",
                        "basejump_stl/bsg_cache",
                        "basejump_stl/bsg_clk_gen",
                        "basejump_stl/bsg_comm_link",
                        "basejump_stl/bsg_dmc",
                        "basejump_stl/bsg_fpu",
                        "basejump_stl/bsg_noc",
                        "basejump_stl/bsg_tag",
                        "basejump_stl/bsg_test",
                        "basejump_stl/bsg_mesosync_io/src",
                        "basejump_stl/bsg_legacy/bsg_fsb",
                        "basejump_stl/bsg_legacy/bsg_tag/config_net/src",
                    ] {
                        incs.push(rtl_c.join(d));
                    }
                    defines.push("XCELIUM".to_string());
                }
                "chipsalliance/Cores-VeeR-EL2" => {
                    pkgs.push(hdr_c.join("common_defines.vh"));
                    pkgs.push(rtl_c.join("Cores-VeeR-EL2/design/include/el2_def.sv"));
                    pkgs.push(rtl_c.join("Cores-VeeR-EL2/design/el2_lockstep_pkg.sv"));
                    pkgs.push(rtl_c.join("Cores-VeeR-EL2/design/el2_mubi_pkg.sv"));
                    pkgs.push(rtl_c.join("Cores-VeeR-EH1/design/lib/beh_lib.sv"));
                    incs.push(rtl_c.join("Cores-VeeR-EL2/design"));
                    incs.push(rtl_c.join("Cores-VeeR-EL2/design/include"));
                    incs.push(hdr_c.clone());
                    defines.push("SYNTHESIS".to_string());
                    if module.starts_with("el2_tmr_") || module == "el2_veer_lockstep" {
                        defines.push("RV_LOCKSTEP_ENABLE".to_string());
                        defines.push("RV_TRIPLE_MODULAR_REDUNDANCY_ENABLE".to_string());
                        defines.push("RV_MUBI_WIDTH=4".to_string());
                        defines.push("RV_MUBI_TRUE=4'hA".to_string());
                        defines.push("RV_MUBI_FALSE=4'h5".to_string());
                        incs.push(rtl_c.join("Cores-VeeR-EL2/design/tmr"));
                    }
                }
                "chipsalliance/Cores-VeeR-EH1" => {
                    pkgs.push(hdr_c.join("common_defines.vh"));
                    pkgs.push(rtl_c.join("Cores-VeeR-EH1/design/include/veer_types.sv"));
                    pkgs.push(rtl_c.join("Cores-VeeR-EH1/design/lib/beh_lib.sv"));
                    pkgs.push(rtl_c.join("Cores-VeeR-EH1/design/lib/mem_lib.sv"));
                    incs.push(rtl_c.join("Cores-VeeR-EH1/design/include"));
                    incs.push(rtl_c.join("Cores-VeeR-EH1/design/lib"));
                    incs.push(hdr_c.clone());
                    defines.push("SYNTHESIS".to_string());
                }
                "ultraembedded/core_soc" => incs.push(rtl_c.join("core_soc/src_v")),
                "ultraembedded/core_usb_host" => incs.push(rtl_c.join("core_usb_host/src_v")),
                "ultraembedded/core_audio" => incs.push(rtl_c.join("core_audio/src_v")),
                _ => {}
            }

            let mmap = &rmods_c[&repo];
            let mut visited = Vec::new();
            collect_deps(&target_path, mmap, &fb_c, &mut visited);
            let mut uniq_files: Vec<String> = Vec::new();
            let mut seen: HashSet<PathBuf> = HashSet::new();
            for p in pkgs
                .into_iter()
                .chain(visited.into_iter().filter(|p| p != &target_path))
                .chain(std::iter::once(target_path.clone()))
            {
                if p.is_file() && seen.insert(p.clone()) {
                    uniq_files.push(p.to_string_lossy().into_owned());
                }
            }
            if uniq_files.len() > 1 {
                uniq_files.insert(0, hdr_c.join("timescale.sv").to_string_lossy().into_owned());
            }

            let mut base_args = vec![
                "--no-formal".to_string(),
                "--frontend".to_string(),
                fe_c.clone(),
                "--top".to_string(),
                module.clone(),
            ];
            for inc in incs {
                if inc.is_dir() {
                    base_args.push("-I".to_string());
                    base_args.push(inc.to_string_lossy().into_owned());
                }
            }
            for d in defines {
                base_args.push("-D".to_string());
                base_args.push(d);
            }
            if repo == "bespoke-silicon-group/basejump_stl" {
                let mut seen_p = HashSet::new();
                let mut search = txt.as_str();
                while let Some(pos) = search.find("`BSG_INV_PARAM") {
                    let after = &search[pos + "`BSG_INV_PARAM".len()..];
                    if let Some(lp) = after.find('(') {
                        if let Some(rp) = after[lp + 1..].find(')') {
                            let pname = after[lp + 1..lp + 1 + rp].trim();
                            if seen_p.insert(pname.to_string()) {
                                let val = bsg_c.get(pname).map(|s| s.as_str()).unwrap_or("4");
                                base_args.push("-G".to_string());
                                base_args.push(format!("{pname}={val}"));
                            }
                        }
                    }
                    search = &search[pos + "`BSG_INV_PARAM".len()..];
                }
            }
            base_args.extend(uniq_files);

            let out1 = Command::new(&bin_s)
                .current_dir(&root_c)
                .envs(env_c.clone())
                .arg("inspect")
                .args(&base_args)
                .args(["--format", "json"])
                .output()
                .expect("run inspect");
            if !out1.status.success() {
                continue;
            }
            let out2 = Command::new(&bin_s)
                .current_dir(&root_c)
                .envs(env_c.clone())
                .arg("dump-btor2")
                .args(&base_args)
                .output()
                .expect("run dump-btor2");
            if out2.status.success() && !out2.stdout.is_empty() {
                let mut pg = pmap.lock().unwrap();
                *pg.entry(repo.clone()).or_insert(0) += 1;
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let pass_map = pass_by_repo.lock().unwrap();
    let total_map = total_by_repo.lock().unwrap();
    let total_pass: usize = pass_map.values().sum();
    eprintln!("=== acceptance_corpus [{fe}] total_pass={total_pass}/400 ===");
    let mut repos_sorted: Vec<_> = total_map.keys().cloned().collect();
    repos_sorted.sort();
    for rp in &repos_sorted {
        eprintln!(
            "  {:<38} {}/{}",
            rp,
            pass_map.get(rp).copied().unwrap_or(0),
            total_map[rp]
        );
    }

    // Every self-contained corpus repo must achieve 100% pass rate on all frontends
    for (repo, expected_total) in [
        ("ZipCPU/dspfilters", 19),
        ("secworks/sha1", 3),
        ("secworks/sha3", 2),
        ("ultraembedded/core_soc", 7),
        ("ultraembedded/core_usb_host", 5),
        ("ultraembedded/core_audio", 7),
        ("alexforencich/verilog-lfsr", 5),
        ("secworks/poly1305", 5),
    ] {
        assert_eq!(total_map.get(repo).copied(), Some(expected_total));
        assert_eq!(
            pass_map.get(repo).copied(),
            Some(expected_total),
            "[{fe}] regression in {repo}"
        );
    }

    // Zero regressions allowed below baseline (247 for slang, >= 261 for vfe)
    let min_expected = if fe == "slang" { 247 } else { 261 };
    assert!(
        total_pass >= min_expected,
        "[{fe}] expected at least {min_expected}/400 corpus modules to pass, got {total_pass}/400"
    );
}
