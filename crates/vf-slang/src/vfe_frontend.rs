//! Pure-Rust SystemVerilog frontend powered by `velosim-frontend/rust` (`vfe-rs`).
//!
//! Zero C++, zero FFI, zero JSON serialization: parses SystemVerilog directly into
//! `vfe::syntax::SyntaxTree`, elaborates into an in-memory `vfe::uhdm::UhdmDatabase`,
//! and lowers directly into `crate::ast::ElaboratedDesign`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use anyhow::{anyhow, bail, Result};
use vfe::parsing::LanguageVersion;
use vfe::syntax::{ParseOptions, SyntaxTree};
use vfe::text::SourceManager;
use vfe::uhdm::vpi::*;
use vfe::uhdm::{ElaborationOptions, UhdmDatabase, UhdmElaborator, UhdmNodeId, UhdmObjectType};

use crate::ast::{
    AssertionExpr, CaseItem, ContAssign, ElaboratedDesign, Expr, MemDecl, ProcessDecl, SeqElement,
    SeqRepetition, SignalDecl, Stmt, TimingJson,
};
use crate::{rewrite_yosys_global_clock, CompileOptions};

#[derive(Debug, Clone)]
struct SigMeta {
    width: u32,
    signed: bool,
    range_left: Option<i64>,
    range_right: Option<i64>,
}

#[derive(Debug, Clone)]
struct MemMeta {
    data_width: u32,
    signed: bool,
    depth: u32,
    low_index: i32,
}

#[derive(Debug, Clone)]
struct FuncMeta {
    width: u32,
    signed: bool,
    params: Vec<String>,
    locals: Vec<(String, u32, bool, Option<UhdmNodeId>)>,
    body: Option<UhdmNodeId>,
    scope_prefix: String,
}

/// Elaborate SystemVerilog files directly using the pure-Rust `vfe-rs` UHDM elaborator
/// with zero JSON and zero C++ FFI.
pub fn elaborate_vfe_rs(opts: &CompileOptions) -> Result<ElaboratedDesign> {
    if opts.files.is_empty() {
        bail!("no SystemVerilog source files provided");
    }

    let mut sm = SourceManager::new();
    for inc in &opts.include_dirs {
        sm.add_user_directories(inc);
    }
    // Also add parent directories of all input files as include search paths
    let mut added_parents: HashSet<PathBuf> = HashSet::new();
    for f in &opts.files {
        if let Some(p) = f.parent() {
            if !p.as_os_str().is_empty() && added_parents.insert(p.to_path_buf()) {
                sm.add_user_directories(p);
            }
        }
    }

    let mut parse_opts = ParseOptions::with_language_version(LanguageVersion::V1800_2017);
    if opts.formal_mode {
        parse_opts.preprocessor.predefines.push("FORMAL".to_string());
    }
    for d in &opts.defines {
        parse_opts.preprocessor.predefines.push(d.clone());
    }

    let mut buffers = Vec::with_capacity(opts.files.len());
    for f in &opts.files {
        let src = std::fs::read_to_string(f)
            .map_err(|e| anyhow!("failed to read '{}': {e}", f.display()))?;
        let text = if src.contains("$global_clock") && !src.contains("global clocking") {
            rewrite_yosys_global_clock(&src, &f.to_string_lossy())
        } else {
            src
        };
        let buf = sm.assign_text_with_name(f.to_string_lossy().into_owned(), text);
        buffers.push(buf);
    }

    let trees: Vec<SyntaxTree> = if buffers.len() > 1 {
        vec![SyntaxTree::from_buffers(&buffers, sm, parse_opts)]
    } else {
        vec![SyntaxTree::from_buffer(
            buffers.into_iter().next().unwrap(),
            sm,
            parse_opts,
        )]
    };

    let mut eopts = ElaborationOptions::new();
    if let Some(top) = &opts.top {
        eopts.top_module = top.clone();
    }
    for p in &opts.params {
        if let Some((k, v)) = p.split_once('=') {
            if let Some(val) = parse_param_int(v.trim()) {
                eopts.param_overrides.insert(k.trim().to_string(), val);
            }
        }
    }

    let tree_refs: Vec<&SyntaxTree> = trees.iter().collect();
    if trees.iter().any(|t| t.diagnostics().has_errors()) {
        let diag_msg: String = trees.iter().map(|t| t.format_diagnostics()).collect();
        bail!("vfe-rs parse failed:\n{}", diag_msg.trim());
    }
    let db = UhdmElaborator::elaborate(&tree_refs, &eopts);
    if !db.elaboration_errors().is_empty() {
        bail!(
            "vfe-rs elaboration failed:\n{}",
            db.elaboration_errors().join("\n")
        );
    }
    lower_uhdm_database(&db, opts)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalUhdmFrontend {
    /// C++26 `velosim-frontend/cpp` (`vfe-cpp`)
    Cpp,
    /// C# .NET 11 `velosim-frontend/csharp` (`vfe-cs-aot` / `vfe-cs.dll`)
    Csharp,
}

fn find_velosim_root() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("VELOSIM_FRONTEND_DIR") {
        let pb = PathBuf::from(p);
        if pb.is_dir() {
            return Some(pb);
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for ancestor in manifest_dir.ancestors() {
        let cand = ancestor.join("velosim-frontend");
        if cand.is_dir() {
            return Some(cand);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors() {
            let cand = ancestor.join("velosim-frontend");
            if cand.is_dir() {
                return Some(cand);
            }
        }
    }
    None
}

fn resolve_dotnet_bin() -> PathBuf {
    if let Ok(p) = std::env::var("VF_DOTNET") {
        return PathBuf::from(p);
    }
    if let Ok(home) = std::env::var("HOME") {
        let cand = PathBuf::from(home).join(".dotnet/dotnet");
        if cand.is_file() {
            return cand;
        }
    }
    PathBuf::from("dotnet")
}

/// Elaborate using `velosim-frontend/cpp` (`vfe-cpp`) or `velosim-frontend/csharp` (`vfe-cs`)
/// via their shared Cap'n Proto packed UHDM binary (`--uhdm`), then lower through `UhdmToAst`.
pub fn elaborate_external_uhdm(
    opts: &CompileOptions,
    backend: ExternalUhdmFrontend,
) -> Result<ElaboratedDesign> {
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let uid = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let uhdm_path = std::env::temp_dir().join(format!("vf_ext_{pid}_{uid}.uhdm"));

    let mut temp_files: Vec<PathBuf> = Vec::new();
    let mut resolved_files: Vec<PathBuf> = Vec::with_capacity(opts.files.len());
    let mut extra_inc_dirs: Vec<PathBuf> = Vec::new();

    for (idx, f) in opts.files.iter().enumerate() {
        if let Ok(src) = std::fs::read_to_string(f) {
            if src.contains("$global_clock") && !src.contains("global clocking") {
                let rewritten = rewrite_yosys_global_clock(&src, &f.to_string_lossy());
                let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("sv");
                let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("src");
                let tmp = std::env::temp_dir()
                    .join(format!("vf_ext_gclk_{stem}_{idx}_{pid}_{uid}.{ext}"));
                std::fs::write(&tmp, rewritten)?;
                if let Some(parent) = f.parent() {
                    if !parent.as_os_str().is_empty() {
                        extra_inc_dirs.push(parent.to_path_buf());
                    }
                }
                temp_files.push(tmp.clone());
                resolved_files.push(tmp);
                continue;
            }
        }
        resolved_files.push(f.clone());
    }

    let mut cmd = match backend {
        ExternalUhdmFrontend::Cpp => {
            let bin = std::env::var("VFE_CPP")
                .or_else(|_| std::env::var("VF_SLANG_CPP"))
                .map(PathBuf::from)
                .ok()
                .or_else(|| {
                    let r = find_velosim_root()?;
                    let candidates = [
                        r.join("cpp/build/vfe-cpp.exe"),
                        r.join("cpp/build/Release/vfe-cpp.exe"),
                        r.join("cpp/build/vfe-cpp"),
                    ];
                    candidates.into_iter().find(|p| p.is_file())
                })
                .filter(|p| p.is_file())
                .unwrap_or_else(|| PathBuf::from("vfe-cpp"));
            Command::new(bin)
        }
        ExternalUhdmFrontend::Csharp => {
            let explicit = std::env::var("VFE_CS")
                .or_else(|_| std::env::var("VF_SLANG_CS"))
                .map(PathBuf::from)
                .ok();
            let candidate = explicit
                .or_else(|| {
                    let root = find_velosim_root()?;
                    let candidates = [
                        root.join("csharp/src/Vfe.Cli/bin/Release/net11.0/win-x64/publish/vfe-cs-aot.exe"),
                        root.join("csharp/src/Vfe.Cli/bin/Release/net11.0/win-x64/publish/slang-cs-aot.exe"),
                        root.join("csharp/src/Vfe.Cli/bin/Release/net11.0/win-x64/publish/vfe-cs.exe"),
                        root.join("csharp/src/Vfe.Cli/bin/Release/net11.0/linux-x64/publish/vfe-cs-aot"),
                        root.join("csharp/src/Vfe.Cli/bin/Release/net11.0/vfe-cs.dll"),
                        root.join("csharp/src/Vfe.Cli/bin/Debug/net11.0/vfe-cs.dll"),
                    ];
                    candidates.into_iter().find(|p| p.is_file())
                })
                .filter(|p| p.is_file())
                .ok_or_else(|| {
                    anyhow!(
                        "vfe-cs-aot / vfe-cs.dll not found; build velosim-frontend/csharp/src/Vfe.Cli or set VFE_CS"
                    )
                })?;
            if candidate.extension().and_then(|e| e.to_str()) == Some("dll") {
                let mut c = Command::new(resolve_dotnet_bin());
                c.arg(candidate);
                c
            } else {
                Command::new(candidate)
            }
        }
    };

    cmd.arg("--uhdm").arg(&uhdm_path);
    if resolved_files.len() > 1 {
        cmd.arg("--single-unit");
    }
    if opts.formal_mode {
        cmd.arg("-DFORMAL");
    }
    for d in &opts.defines {
        cmd.arg(format!("-D{d}"));
    }
    for inc in &opts.include_dirs {
        cmd.arg("-I")
            .arg(crate::strip_win_verbatim(inc.to_string_lossy().into_owned()));
    }
    for inc in &extra_inc_dirs {
        cmd.arg("-I")
            .arg(crate::strip_win_verbatim(inc.to_string_lossy().into_owned()));
    }
    for f in &opts.files {
        if let Some(p) = f.parent() {
            if !p.as_os_str().is_empty() {
                cmd.arg("-I")
                    .arg(crate::strip_win_verbatim(p.to_string_lossy().into_owned()));
            }
        }
    }
    if let Some(top) = &opts.top {
        cmd.arg("--top").arg(top);
    }
    for p in &opts.params {
        if let Some((k, v)) = p.split_once('=') {
            if let Some(val) = parse_param_int(v.trim()) {
                cmd.arg("-G").arg(format!("{}={}", k.trim(), val));
            }
        }
    }
    for f in &resolved_files {
        cmd.arg(crate::strip_win_verbatim(f.to_string_lossy().into_owned()));
    }

    let output = cmd.output().map_err(|e| {
        anyhow!("failed to invoke external velosim-frontend ({backend:?}): {e}")
    })?;

    for tmp in &temp_files {
        let _ = std::fs::remove_file(tmp);
    }

    if !output.status.success() {
        let _ = std::fs::remove_file(&uhdm_path);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        bail!(
            "external velosim-frontend ({backend:?}) failed (status {}):\n{stderr}{stdout}",
            output.status
        );
    }

    let bytes = std::fs::read(&uhdm_path).map_err(|e| {
        anyhow!("failed to read packed UHDM from {}: {e}", uhdm_path.display())
    })?;
    let _ = std::fs::remove_file(&uhdm_path);

    let db = UhdmDatabase::from_packed_bytes(&bytes)
        .map_err(|e| anyhow!("failed to decode packed UHDM from {backend:?}: {e}"))?;
    lower_uhdm_database(&db, opts)
}

fn lower_uhdm_database(db: &UhdmDatabase, opts: &CompileOptions) -> Result<ElaboratedDesign> {
    let design_id = *db
        .designs()
        .first()
        .ok_or_else(|| anyhow!("UHDM elaboration produced no design root"))?;
    let design_node = db.node(design_id);
    let top_modules = design_node.get_list_field("TopModules");
    let matches_top = |id: UhdmNodeId, req: &str| -> bool {
        let n = db.node(id);
        let def = n.get_string_field("VpiDefName").unwrap_or("");
        let name = n.get_string_field("VpiName").unwrap_or("");
        def == req || def.strip_prefix("work@") == Some(req) || name == req
    };
    let top_id = if let Some(req_top) = &opts.top {
        top_modules
            .iter()
            .copied()
            .find(|&id| matches_top(id, req_top))
            .or_else(|| {
                design_node
                    .get_list_field("AllModules")
                    .iter()
                    .copied()
                    .find(|&id| matches_top(id, req_top))
            })
            .ok_or_else(|| anyhow!("top module '{req_top}' not found in vfe UHDM database"))?
    } else {
        *top_modules
            .first()
            .or_else(|| design_node.get_list_field("AllModules").first())
            .ok_or_else(|| anyhow!("no top module found in vfe UHDM database"))?
    };

    let raw_top_name = db
        .node(top_id)
        .get_string_field("VpiDefName")
        .or_else(|| db.node(top_id).get_string_field("VpiName"))
        .unwrap_or("top");
    let top_name = raw_top_name
        .strip_prefix("work@")
        .unwrap_or(raw_top_name)
        .to_string();

    let mut conv = UhdmToAst {
        db,
        signals: Vec::new(),
        signal_index: HashMap::new(),
        sig_meta: HashMap::new(),
        memories: Vec::new(),
        mem_meta: HashMap::new(),
        assigns: Vec::new(),
        processes: Vec::new(),
        funcs: HashMap::new(),
        params: HashMap::new(),
        string_params: HashMap::new(),
        struct_fields: HashMap::new(),
        local_scope_vars: Vec::new(),
        local_array_meta: Vec::new(),
        top_name: top_name.clone(),
        skipped_vars: HashSet::new(),
    };

    // Pass 1a: collect functions from all elaborated packages and compilation-unit ($unit) scope
    let design_node = db.node(design_id);
    for &fid in design_node.get_list_field("Task_funcs") {
        let fn_node = db.node(fid);
        if fn_node.object_type() == UhdmObjectType::Function {
            if let Some(fname) = fn_node.get_string_field("VpiName") {
                let (w, s) = fn_node
                    .get_ref_field("Return")
                    .map(|r| {
                        let (rw, rs, _, _) = conv.decl_width_signed_range(r);
                        (rw, rs)
                    })
                    .unwrap_or((32, false));
                let params: Vec<String> = fn_node
                    .get_list_field("Io_decls")
                    .iter()
                    .filter_map(|&io| {
                        let pname = db.node(io).get_string_field("VpiName")?.to_string();
                        conv.record_struct_fields(&pname, io);
                        Some(pname)
                    })
                    .collect();
                let locals: Vec<(String, u32, bool, Option<UhdmNodeId>)> = fn_node
                    .get_list_field("Variables")
                    .iter()
                    .filter_map(|&vid| {
                        let vn = db.node(vid);
                        let vname = vn.get_string_field("VpiName")?.to_string();
                        conv.record_struct_fields(&vname, vid);
                        let (vw, vs, _, _) = conv.decl_width_signed_range(vid);
                        let vinit = vn.get_ref_field("Expr");
                        Some((vname, vw.max(1), vs, vinit))
                    })
                    .collect();
                let body = fn_node.get_ref_field("Stmt");
                let meta = FuncMeta {
                    width: w,
                    signed: s,
                    params,
                    locals,
                    body,
                    scope_prefix: String::new(),
                };
                conv.funcs.entry(fname.to_string()).or_insert(meta);
            }
        }
    }
    for &pkg_id in db.node(design_id).get_list_field("AllPackages") {
        let pkg = db.node(pkg_id);
        let pkg_name = pkg.get_string_field("VpiName").unwrap_or("").to_string();
        let pkg_prefix = if pkg_name.is_empty() {
            String::new()
        } else {
            format!("{pkg_name}.")
        };
        conv.collect_scope_params(pkg_id, &pkg_prefix, if pkg_name.is_empty() { None } else { Some(&pkg_name) });
        for &fid in pkg.get_list_field("Task_funcs") {
            let fn_node = db.node(fid);
            if fn_node.object_type() == UhdmObjectType::Function {
                if let Some(fname) = fn_node.get_string_field("VpiName") {
                    let (w, s) = fn_node
                        .get_ref_field("Return")
                        .map(|r| {
                            let (rw, rs, _, _) = conv.decl_width_signed_range(r);
                            (rw, rs)
                        })
                        .unwrap_or((32, false));
                    let params: Vec<String> = fn_node
                        .get_list_field("Io_decls")
                        .iter()
                        .filter_map(|&io| {
                            let pname = db.node(io).get_string_field("VpiName")?.to_string();
                            conv.record_struct_fields(&pname, io);
                            Some(pname)
                        })
                        .collect();
                    let locals: Vec<(String, u32, bool, Option<UhdmNodeId>)> = fn_node
                        .get_list_field("Variables")
                        .iter()
                        .filter_map(|&vid| {
                            let vn = db.node(vid);
                            let vname = vn.get_string_field("VpiName")?.to_string();
                            conv.record_struct_fields(&vname, vid);
                            let (vw, vs, _, _) = conv.decl_width_signed_range(vid);
                            let vinit = vn.get_ref_field("Expr");
                            Some((vname, vw.max(1), vs, vinit))
                        })
                        .collect();
                    let body = fn_node.get_ref_field("Stmt");
                    let meta = FuncMeta {
                        width: w,
                        signed: s,
                        params,
                        locals,
                        body,
                        scope_prefix: pkg_prefix.clone(),
                    };
                    if !pkg_name.is_empty() {
                        conv.funcs.insert(format!("{pkg_name}::{fname}"), meta.clone());
                    }
                    conv.funcs.entry(fname.to_string()).or_insert(meta);
                }
            }
        }
    }

    // Pass 1b: collect all signals, memories, parameters, and functions across hierarchy
    conv.collect_decls_module(top_id, "", true);
    // Pass 2: lower continuous assignments, port connections, and processes
    conv.lower_body_module(top_id, "");

    Ok(ElaboratedDesign {
        module: top_name,
        signals: conv.signals,
        memories: conv.memories,
        assigns: conv.assigns,
        processes: conv.processes,
    })
}

fn parse_param_int(s: &str) -> Option<i64> {
    let s = s.trim().replace('_', "");
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return i64::from_str_radix(hex, 16).ok();
    }
    if let Some((_, rest)) = s.split_once('\'') {
        let rest = rest.trim_start_matches(['s', 'S']);
        if let Some(hex) = rest.strip_prefix(['h', 'H']) {
            return i64::from_str_radix(hex, 16).ok();
        }
        if let Some(bin) = rest.strip_prefix(['b', 'B']) {
            return i64::from_str_radix(bin, 2).ok();
        }
        if let Some(dec) = rest.strip_prefix(['d', 'D']) {
            return dec.parse::<i64>().ok();
        }
    }
    s.parse::<i64>().ok()
}

struct UhdmToAst<'a> {
    db: &'a UhdmDatabase,
    signals: Vec<SignalDecl>,
    signal_index: HashMap<String, usize>,
    sig_meta: HashMap<String, SigMeta>,
    memories: Vec<MemDecl>,
    mem_meta: HashMap<String, MemMeta>,
    assigns: Vec<ContAssign>,
    processes: Vec<ProcessDecl>,
    funcs: HashMap<String, FuncMeta>,
    params: HashMap<String, (u32, bool, String)>,
    string_params: HashMap<String, String>,
    struct_fields: HashMap<String, HashMap<String, (u32, u32)>>,
    local_scope_vars: Vec<String>,
    local_array_meta: Vec<(String, MemMeta)>,
    /// Name of the elaborated top module (used to resolve `$root.<top>.<path>` hierarchical references).
    top_name: String,
    /// Non-synthesizable variables (virtual interfaces, classes, chandles) that are skipped during lowering.
    skipped_vars: HashSet<String>,
}

impl<'a> UhdmToAst<'a> {
    fn lookup_local_array(&self, name: &str) -> Option<&MemMeta> {
        self.local_array_meta
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, mm)| mm)
    }

    fn const_node_signed(&self, id: UhdmNodeId) -> bool {
        let n = self.db.node(id);
        if n.get_bool_field("VpiSigned") {
            return true;
        }
        if let Some(ts) = n.get_ref_field("Typespec") {
            if self.db.node(self.unwrap_typespec(ts)).get_bool_field("VpiSigned") {
                return true;
            }
        }
        if n.get_int_field("VpiConstType") == Some(VPI_INT_CONST as i64) {
            return true;
        }
        if let Some(dec) = n.get_string_field("VpiDecompile") {
            if dec.contains("'s") || dec.contains("'S") {
                return true;
            }
        }
        false
    }

    fn loc_str(&self, id: UhdmNodeId) -> String {
        let n = self.db.node(id);
        if n.file.is_empty() && n.line_no == 0 {
            String::new()
        } else {
            format!("{}:{}:{}", n.file, n.line_no, n.column_no)
        }
    }

    fn eval_const_i64(&self, id: UhdmNodeId) -> Option<i64> {
        let n = self.db.node(id);
        match n.object_type() {
            UhdmObjectType::Constant => {
                let v = n.get_string_field("VpiValue")?;
                parse_vpi_value_i64(v)
            }
            UhdmObjectType::Operation => {
                let op = n.get_int_field("VpiOpType").unwrap_or(0) as i32;
                let ops = n.get_list_field("Operands");
                if ops.len() == 1 {
                    let a = self.eval_const_i64(ops[0])?;
                    match op {
                        VPI_MINUS_OP => Some(a.wrapping_neg()),
                        VPI_PLUS_OP => Some(a),
                        VPI_BIT_NEG_OP => Some(!a),
                        VPI_NOT_OP => Some(i64::from(a == 0)),
                        _ => None,
                    }
                } else if ops.len() == 2 {
                    let a = self.eval_const_i64(ops[0])?;
                    let b = self.eval_const_i64(ops[1])?;
                    match op {
                        VPI_ADD_OP => Some(a.wrapping_add(b)),
                        VPI_SUB_OP => Some(a.wrapping_sub(b)),
                        VPI_MULT_OP => Some(a.wrapping_mul(b)),
                        VPI_DIV_OP if b != 0 => Some(a / b),
                        VPI_MOD_OP if b != 0 => Some(a % b),
                        VPI_L_SHIFT_OP => Some(a.wrapping_shl(b as u32)),
                        VPI_R_SHIFT_OP => Some(((a as u64).wrapping_shr(b as u32)) as i64),
                        VPI_BIT_AND_OP => Some(a & b),
                        VPI_BIT_OR_OP => Some(a | b),
                        VPI_BIT_XOR_OP => Some(a ^ b),
                        _ => None,
                    }
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn typespec_width_signed_range(&self, ts_id: UhdmNodeId) -> (u32, bool, Option<i64>, Option<i64>) {
        let ts_id = self.unwrap_typespec(ts_id);
        let n = self.db.node(ts_id);
        let signed = n.get_bool_field("VpiSigned");
        if let Some(sz) = n.get_int_field("VpiSize") {
            if sz > 0 {
                let (rl, rr) = self.extract_single_range(n.get_list_field("Ranges"));
                return (sz as u32, signed, rl, rr);
            }
        }
        match n.object_type() {
            UhdmObjectType::IntTypespec | UhdmObjectType::IntegerTypespec => (32, signed, Some(31), Some(0)),
            UhdmObjectType::ShortIntTypespec => (16, signed, Some(15), Some(0)),
            UhdmObjectType::LongIntTypespec => (64, signed, Some(63), Some(0)),
            UhdmObjectType::ByteTypespec => (8, signed, Some(7), Some(0)),
            UhdmObjectType::TimeTypespec => (64, false, Some(63), Some(0)),
            UhdmObjectType::LogicTypespec | UhdmObjectType::BitTypespec => {
                let ranges = n.get_list_field("Ranges");
                if ranges.is_empty() {
                    (1, signed, None, None)
                } else {
                    let (rl, rr) = self.extract_single_range(ranges);
                    let w = match (rl, rr) {
                        (Some(l), Some(r)) => ((l - r).unsigned_abs() as u32) + 1,
                        _ => 1,
                    };
                    (w, signed, rl, rr)
                }
            }
            UhdmObjectType::PackedArrayTypespec => {
                let elem_w = n
                    .get_ref_field("Elem_typespec")
                    .map(|e| self.typespec_width_signed_range(e).0)
                    .unwrap_or(1);
                let ranges = n.get_list_field("Ranges");
                let mut mult = 1u32;
                let mut first_range = (None, None);
                for (i, &rid) in ranges.iter().enumerate() {
                    let rn = self.db.node(rid);
                    let l = rn.get_ref_field("Left_expr").and_then(|e| self.eval_const_i64(e));
                    let r = rn.get_ref_field("Right_expr").and_then(|e| self.eval_const_i64(e));
                    if i == 0 {
                        first_range = (l, r);
                    }
                    if let (Some(lv), Some(rv)) = (l, r) {
                        mult = mult.saturating_mul(((lv - rv).unsigned_abs() as u32) + 1);
                    }
                }
                (elem_w.saturating_mul(mult).max(1), signed, first_range.0, first_range.1)
            }
            UhdmObjectType::EnumTypespec => {
                if let Some(base) = n.get_ref_field("Base_typespec") {
                    self.typespec_width_signed_range(base)
                } else {
                    (32, signed, Some(31), Some(0))
                }
            }
            UhdmObjectType::StructTypespec | UhdmObjectType::UnionTypespec => {
                let mut total = 0u32;
                for &mid in n.get_list_field("Members") {
                    if let Some(mts) = self.db.node(mid).get_ref_field("Typespec") {
                        let (mw, _, _, _) = self.typespec_width_signed_range(mts);
                        if n.object_type() == UhdmObjectType::UnionTypespec {
                            total = total.max(mw);
                        } else {
                            total += mw;
                        }
                    }
                }
                let w = total.max(1);
                (w, signed, Some(w as i64 - 1), Some(0))
            }
            _ => (1, signed, None, None),
        }
    }

    fn extract_single_range(&self, ranges: &[UhdmNodeId]) -> (Option<i64>, Option<i64>) {
        if let Some(&rid) = ranges.first() {
            let rn = self.db.node(rid);
            let l = rn.get_ref_field("Left_expr").and_then(|e| self.eval_const_i64(e));
            let r = rn.get_ref_field("Right_expr").and_then(|e| self.eval_const_i64(e));
            (l, r)
        } else {
            (None, None)
        }
    }

    fn decl_width_signed_range(&self, id: UhdmNodeId) -> (u32, bool, Option<i64>, Option<i64>) {
        let n = self.db.node(id);
        let mut signed = n.get_bool_field("VpiSigned");
        let ranges = n.get_list_field("Ranges");
        if let Some(ts) = n.get_ref_field("Typespec") {
            let (ts_w, ts_s, ts_l, ts_r) = self.typespec_width_signed_range(ts);
            signed = signed || ts_s;
            if !ranges.is_empty() && ts_w == 1 {
                let (rl, rr) = self.extract_single_range(ranges);
                if let (Some(l), Some(r)) = (rl, rr) {
                    return (((l - r).unsigned_abs() as u32) + 1, signed, Some(l), Some(r));
                }
            }
            return (ts_w, signed, ts_l, ts_r);
        }
        if !ranges.is_empty() {
            let (rl, rr) = self.extract_single_range(ranges);
            if let (Some(l), Some(r)) = (rl, rr) {
                return (((l - r).unsigned_abs() as u32) + 1, signed, Some(l), Some(r));
            }
        }
        if let Some(sz) = n.get_int_field("VpiSize") {
            if sz > 0 {
                return (sz as u32, signed, Some(sz - 1), Some(0));
            }
        }
        (1, signed, None, None)
    }

    fn extract_attrs(&self, id: UhdmNodeId) -> Vec<String> {
        self.db
            .node(id)
            .get_list_field("Attributes")
            .iter()
            .filter_map(|&aid| self.db.node(aid).get_string_field("VpiName").map(|s| s.to_string()))
            .collect()
    }

    fn unwrap_typespec(&self, mut id: UhdmNodeId) -> UhdmNodeId {
        for _ in 0..4 {
            let n = self.db.node(id);
            if n.object_type() == UhdmObjectType::RefTypespec {
                if let Some(act) = n.get_ref_field("Actual_typespec") {
                    id = act;
                    continue;
                }
            }
            break;
        }
        id
    }

    fn collect_struct_fields_rec(
        &self,
        raw_ts_id: UhdmNodeId,
        field_prefix: &str,
        base_lo: u32,
        fmap: &mut HashMap<String, (u32, u32)>,
        depth: usize,
    ) {
        if depth > 12 {
            return;
        }
        let ts_id = self.unwrap_typespec(raw_ts_id);
        let ts = self.db.node(ts_id);
        if ts.object_type() == UhdmObjectType::UnionTypespec {
            for &mid in ts.get_list_field("Members") {
                let mn = self.db.node(mid);
                let mname = mn.get_string_field("VpiName").unwrap_or("").to_string();
                let mts = mn.get_ref_field("Typespec");
                let mw = mts
                    .map(|t| self.typespec_width_signed_range(t).0)
                    .unwrap_or(1)
                    .max(1);
                if !mname.is_empty() {
                    let key = if field_prefix.is_empty() {
                        mname
                    } else {
                        format!("{field_prefix}.{mname}")
                    };
                    fmap.insert(key.clone(), (base_lo + mw - 1, base_lo));
                    if let Some(sub_ts) = mts {
                        self.collect_struct_fields_rec(sub_ts, &key, base_lo, fmap, depth + 1);
                    }
                }
            }
            return;
        }
        if ts.object_type() != UhdmObjectType::StructTypespec {
            return;
        }
        let members = ts.get_list_field("Members");
        let mut widths: Vec<(String, u32, Option<UhdmNodeId>)> = Vec::new();
        let mut total = 0u32;
        for &mid in members {
            let mn = self.db.node(mid);
            let mname = mn.get_string_field("VpiName").unwrap_or("").to_string();
            let mts = mn.get_ref_field("Typespec");
            let mw = mts
                .map(|t| self.typespec_width_signed_range(t).0)
                .unwrap_or(1)
                .max(1);
            total += mw;
            widths.push((mname, mw, mts));
        }
        let mut hi = total;
        for (mname, mw, mts) in widths {
            let lo = hi - mw;
            if !mname.is_empty() {
                let key = if field_prefix.is_empty() {
                    mname
                } else {
                    format!("{field_prefix}.{mname}")
                };
                fmap.insert(key.clone(), (base_lo + hi - 1, base_lo + lo));
                if let Some(sub_ts) = mts {
                    self.collect_struct_fields_rec(sub_ts, &key, base_lo + lo, fmap, depth + 1);
                }
            }
            hi = lo;
        }
    }

    fn record_struct_fields(&mut self, full_name: &str, decl_id: UhdmNodeId) {
        let mut cur = decl_id;
        if let Some(ag) = self.db.node(cur).get_ref_field("Actual_group") {
            cur = ag;
        }
        let Some(raw_ts_id) = self.db.node(cur).get_ref_field("Typespec") else {
            return;
        };
        let mut fmap = HashMap::new();
        self.collect_struct_fields_rec(raw_ts_id, "", 0, &mut fmap, 0);
        if !fmap.is_empty() {
            self.struct_fields.insert(full_name.to_string(), fmap);
        }
    }

    fn resolve_string_expr(&self, id: UhdmNodeId, prefix: &str) -> Option<String> {
        let n = self.db.node(id);
        match n.object_type() {
            UhdmObjectType::Constant => n
                .get_string_field("VpiValue")
                .and_then(|v| v.strip_prefix("STRING:"))
                .map(|s| s.to_string()),
            UhdmObjectType::Parameter | UhdmObjectType::RefObj => {
                let raw = n.get_string_field("VpiName")?;
                let candidate = format!("{prefix}{raw}");
                if let Some(s) = self.string_params.get(&candidate) {
                    return Some(s.clone());
                }
                let mut cur = prefix.trim_end_matches('.');
                while !cur.is_empty() {
                    if let Some(dot) = cur.rfind('.') {
                        cur = &cur[..dot];
                        if let Some(s) = self.string_params.get(&format!("{cur}.{raw}")) {
                            return Some(s.clone());
                        }
                    } else {
                        break;
                    }
                }
                self.string_params.get(raw).cloned()
            }
            _ => None,
        }
    }

    fn register_signal(
        &mut self,
        full_name: String,
        width: u32,
        signed: bool,
        direction: String,
        init: Option<Expr>,
        attrs: Vec<String>,
        is_net: bool,
        range_left: Option<i64>,
        range_right: Option<i64>,
    ) {
        let w = width.max(1);
        if let Some(&idx) = self.signal_index.get(&full_name) {
            let existing = &mut self.signals[idx];
            if existing.direction == "internal" && direction != "internal" {
                existing.direction = direction;
            }
            if existing.width <= 1 && w > 1 {
                existing.width = w;
            }
            existing.signed = existing.signed || signed;
            if existing.init.is_none() && init.is_some() {
                existing.init = init;
            }
            for a in attrs {
                if !existing.attrs.contains(&a) {
                    existing.attrs.push(a);
                }
            }
            if is_net {
                existing.is_net = true;
            }
            let meta = self.sig_meta.entry(full_name).or_insert(SigMeta {
                width: w,
                signed,
                range_left,
                range_right,
            });
            if meta.width <= 1 && w > 1 {
                meta.width = w;
            }
            meta.signed = meta.signed || signed;
            if meta.range_left.is_none() {
                meta.range_left = range_left;
                meta.range_right = range_right;
            }
            return;
        }
        let idx = self.signals.len();
        self.signal_index.insert(full_name.clone(), idx);
        self.sig_meta.insert(
            full_name.clone(),
            SigMeta {
                width: w,
                signed,
                range_left,
                range_right,
            },
        );
        self.signals.push(SignalDecl {
            name: full_name,
            width: w,
            signed,
            direction,
            init,
            attrs,
            is_net,
        });
    }

    fn collect_scope_params(&mut self, scope_id: UhdmNodeId, prefix: &str, pkg_name: Option<&str>) {
        let node = self.db.node(scope_id);

        // Parameters (for constant lookup if referenced by name)
        for &pid in node.get_list_field("Parameters") {
            let pn = self.db.node(pid);
            if let Some(pname) = pn.get_string_field("VpiName") {
                if let Some(vstr) = pn.get_string_field("VpiValue") {
                    if let Some(sval) = vstr.strip_prefix("STRING:") {
                        if let Some(pkg) = pkg_name {
                            self.string_params.insert(format!("{pkg}::{pname}"), sval.to_string());
                            self.string_params.entry(pname.to_string()).or_insert_with(|| sval.to_string());
                        }
                        self.string_params.insert(format!("{prefix}{pname}"), sval.to_string());
                    } else {
                        let sz = pn.get_int_field("VpiSize").unwrap_or(32).max(1) as u32;
                        let val = parse_vpi_value_bits(vstr, sz, self.const_node_signed(pid));
                        if let Some(pkg) = pkg_name {
                            self.params.insert(format!("{pkg}::{pname}"), val.clone());
                            self.params.entry(pname.to_string()).or_insert_with(|| val.clone());
                        }
                        self.params.insert(format!("{prefix}{pname}"), val);
                    }
                }
            }
        }
        for &paid in node.get_list_field("Param_assigns") {
            let pan = self.db.node(paid);
            if let (Some(lhs), Some(rhs)) = (pan.get_ref_field("Lhs"), pan.get_ref_field("Rhs")) {
                if let Some(pname) = self.db.node(lhs).get_string_field("VpiName") {
                    if let Some(vstr) = self.db.node(rhs).get_string_field("VpiValue") {
                        if let Some(sval) = vstr.strip_prefix("STRING:") {
                            if let Some(pkg) = pkg_name {
                                self.string_params.insert(format!("{pkg}::{pname}"), sval.to_string());
                                self.string_params.entry(pname.to_string()).or_insert_with(|| sval.to_string());
                            }
                            self.string_params.insert(format!("{prefix}{pname}"), sval.to_string());
                        } else {
                            let rn = self.db.node(rhs);
                            let sz = rn.get_int_field("VpiSize").unwrap_or(32).max(1) as u32;
                            let is_signed = self.const_node_signed(lhs) || self.const_node_signed(rhs);
                            let val = parse_vpi_value_bits(vstr, sz, is_signed);
                            if let Some(pkg) = pkg_name {
                                self.params.insert(format!("{pkg}::{pname}"), val.clone());
                                self.params.entry(pname.to_string()).or_insert_with(|| val.clone());
                            }
                            self.params.insert(format!("{prefix}{pname}"), val);
                        }
                    }
                }
            }
        }
    }

    fn is_non_synthesizable_var(&self, vid: UhdmNodeId) -> bool {
        let vn = self.db.node(vid);
        match vn.object_type() {
            UhdmObjectType::VirtualInterfaceVar
            | UhdmObjectType::ClassVar
            | UhdmObjectType::ChandleVar => return true,
            UhdmObjectType::ArrayVar => {
                if vn
                    .get_list_field("Variables")
                    .iter()
                    .any(|&c| self.is_non_synthesizable_var(c))
                {
                    return true;
                }
            }
            _ => {}
        }
        if let Some(ts) = vn.get_ref_field("Typespec") {
            let ts = self.unwrap_typespec(ts);
            matches!(
                self.db.node(ts).object_type(),
                UhdmObjectType::InterfaceTypespec
                    | UhdmObjectType::ClassTypespec
                    | UhdmObjectType::ChandleTypespec
            )
        } else {
            false
        }
    }

    fn expr_refs_skipped_var(&self, e: &Expr) -> bool {
        match e {
            Expr::Ref { name, .. } => self.skipped_vars.contains(name),
            Expr::BitSelect { value, .. }
            | Expr::MemSelect { value, .. }
            | Expr::RangeSelect { value, .. } => self.expr_refs_skipped_var(value),
            _ => false,
        }
    }

    fn collect_decls_scope(&mut self, scope_id: UhdmNodeId, prefix: &str, is_top: bool) {
        self.collect_scope_params(scope_id, prefix, None);
        let node = self.db.node(scope_id);

        // Module Ports (UhdmElaborator stores ANSI/non-ANSI module ports in `Ports`)
        for &port_id in node.get_list_field("Ports") {
            let pn = self.db.node(port_id);
            if let Some(lc) = pn.get_ref_field("Low_conn") {
                let target = self.db.node(lc).get_ref_field("Actual_group").unwrap_or(lc);
                if self.db.node(target).object_type() == UhdmObjectType::ArrayVar {
                    continue;
                }
            }
            if let Some(name) = pn.get_string_field("VpiName") {
                let raw_dir = pn.get_int_field("VpiDirection").unwrap_or(0) as i32;
                let dir = if is_top {
                    match raw_dir {
                        VPI_INPUT => "input",
                        VPI_OUTPUT => "output",
                        VPI_INOUT => "inout",
                        _ => "internal",
                    }
                } else {
                    "internal"
                };
                let (w, s, rl, rr) = pn
                    .get_ref_field("Low_conn")
                    .map(|lc| self.decl_width_signed_range(lc))
                    .unwrap_or_else(|| self.decl_width_signed_range(port_id));
                let attrs = self.extract_attrs(port_id);
                let full = format!("{prefix}{name}");
                if let Some(lc) = pn.get_ref_field("Low_conn") {
                    self.record_struct_fields(&full, lc);
                } else {
                    self.record_struct_fields(&full, port_id);
                }
                self.register_signal(
                    full,
                    w,
                    s,
                    dir.to_string(),
                    None,
                    attrs,
                    matches!(raw_dir, VPI_INPUT | VPI_INOUT),
                    rl,
                    rr,
                );
            }
        }

        // IO declarations
        for &io_id in node.get_list_field("Io_decls") {
            let ion = self.db.node(io_id);
            if let Some(name) = ion.get_string_field("VpiName") {
                let raw_dir = ion.get_int_field("VpiDirection").unwrap_or(0) as i32;
                let dir = if is_top {
                    match raw_dir {
                        VPI_INPUT => "input",
                        VPI_OUTPUT => "output",
                        VPI_INOUT => "inout",
                        _ => "internal",
                    }
                } else {
                    "internal"
                };
                let (w, s, rl, rr) = self.decl_width_signed_range(io_id);
                let attrs = self.extract_attrs(io_id);
                let full = format!("{prefix}{name}");
                self.record_struct_fields(&full, io_id);
                self.register_signal(
                    full,
                    w,
                    s,
                    dir.to_string(),
                    None,
                    attrs,
                    matches!(raw_dir, VPI_INPUT | VPI_INOUT),
                    rl,
                    rr,
                );
            }
        }

        // Nets
        for &nid in node.get_list_field("Nets") {
            let nn = self.db.node(nid);
            if let Some(name) = nn.get_string_field("VpiName") {
                let (w, s, rl, rr) = self.decl_width_signed_range(nid);
                let attrs = self.extract_attrs(nid);
                let full = format!("{prefix}{name}");
                self.record_struct_fields(&full, nid);
                self.register_signal(
                    full,
                    w,
                    s,
                    "internal".to_string(),
                    None,
                    attrs,
                    true,
                    rl,
                    rr,
                );
            }
        }

        // Variables (scalar/vector regs + unpacked ArrayVars)
        for &vid in node.get_list_field("Variables") {
            let vn = self.db.node(vid);
            let Some(name) = vn.get_string_field("VpiName") else {
                continue;
            };
            let full = format!("{prefix}{name}");
            if self.is_non_synthesizable_var(vid) {
                self.skipped_vars.insert(full);
                continue;
            }
            if vn.object_type() == UhdmObjectType::ArrayVar {
                let (dw, signed, depth, lo_idx) = self.extract_array_var_meta(vid);
                if !self.mem_meta.contains_key(&full) {
                    self.mem_meta.insert(
                        full.clone(),
                        MemMeta {
                            data_width: dw,
                            signed,
                            depth,
                            low_index: lo_idx,
                        },
                    );
                    self.memories.push(MemDecl {
                        name: full,
                        data_width: dw,
                        depth,
                        lo_index: lo_idx,
                    });
                }
            } else {
                let (w, s, rl, rr) = self.decl_width_signed_range(vid);
                let attrs = self.extract_attrs(vid);
                let init = vn.get_ref_field("Expr").map(|e| self.lower_expr(e, prefix));
                self.record_struct_fields(&full, vid);
                self.register_signal(
                    full,
                    w,
                    s,
                    "internal".to_string(),
                    init,
                    attrs,
                    false,
                    rl,
                    rr,
                );
            }
        }

        // Functions
        for &fid in node.get_list_field("Task_funcs") {
            let fn_node = self.db.node(fid);
            if fn_node.object_type() == UhdmObjectType::Function {
                if let Some(fname) = fn_node.get_string_field("VpiName") {
                    let (w, s) = fn_node
                        .get_ref_field("Return")
                        .map(|r| {
                            let (rw, rs, _, _) = self.decl_width_signed_range(r);
                            (rw, rs)
                        })
                        .unwrap_or((32, false));
                    let params: Vec<String> = fn_node
                        .get_list_field("Io_decls")
                        .iter()
                        .filter_map(|&io| {
                            let pname = self.db.node(io).get_string_field("VpiName")?.to_string();
                            self.record_struct_fields(&pname, io);
                            Some(pname)
                        })
                        .collect();
                    let locals: Vec<(String, u32, bool, Option<UhdmNodeId>)> = fn_node
                        .get_list_field("Variables")
                        .iter()
                        .filter_map(|&vid| {
                            let vn = self.db.node(vid);
                            let vname = vn.get_string_field("VpiName")?.to_string();
                            self.record_struct_fields(&vname, vid);
                            let (vw, vs, _, _) = self.decl_width_signed_range(vid);
                            let vinit = vn.get_ref_field("Expr");
                            Some((vname, vw.max(1), vs, vinit))
                        })
                        .collect();
                    let body = fn_node.get_ref_field("Stmt");
                    self.funcs.insert(
                        format!("{prefix}{fname}"),
                        FuncMeta {
                            width: w,
                            signed: s,
                            params,
                            locals,
                            body,
                            scope_prefix: prefix.to_string(),
                        },
                    );
                }
            }
        }

        // Block-local variables inside processes (e.g., `always @* begin : qr reg [31:0] a0; ...`)
        for &proc_id in node.get_list_field("Process") {
            let pn = self.db.node(proc_id);
            if let Some(stmt_id) = pn.get_ref_field("Stmt") {
                self.collect_decls_stmt(stmt_id, prefix);
            }
        }

        // Recurse into generate scopes
        for &gid in node.get_list_field("Gen_scopes") {
            let gname = self
                .db
                .node(gid)
                .get_string_field("VpiName")
                .unwrap_or("gen");
            let gprefix = if gname.is_empty() {
                prefix.to_string()
            } else {
                format!("{prefix}{gname}.")
            };
            self.collect_decls_scope(gid, &gprefix, false);
        }
        for &gaid in node.get_list_field("Gen_scope_arrays") {
            let gan = self.db.node(gaid);
            let ganame = gan.get_string_field("VpiName").unwrap_or("gen");
            for (idx, &gid) in gan.get_list_field("Gen_scopes").iter().enumerate() {
                let gname = self
                    .db
                    .node(gid)
                    .get_string_field("VpiName")
                    .unwrap_or("");
                let seg = if gname.is_empty() {
                    format!("{ganame}[{idx}]")
                } else {
                    gname.to_string()
                };
                self.collect_decls_scope(gid, &format!("{prefix}{seg}."), false);
            }
        }

        // Recurse into child module instances
        for &cid in node.get_list_field("Modules") {
            let cname = self
                .db
                .node(cid)
                .get_string_field("VpiName")
                .unwrap_or("inst");
            self.collect_decls_module(cid, &format!("{prefix}{cname}."), false);
        }
    }

    fn collect_decls_module(&mut self, mod_id: UhdmNodeId, prefix: &str, is_top: bool) {
        self.collect_decls_scope(mod_id, prefix, is_top);
    }

    fn collect_decls_stmt(&mut self, stmt_id: UhdmNodeId, prefix: &str) {
        let n = self.db.node(stmt_id);
        match n.object_type() {
            UhdmObjectType::Begin | UhdmObjectType::NamedBegin => {
                let is_named = n.object_type() == UhdmObjectType::NamedBegin
                    && n.get_string_field("VpiName").is_some_and(|s| !s.is_empty());
                let bprefix = if is_named {
                    format!("{prefix}{}.", n.get_string_field("VpiName").unwrap())
                } else {
                    prefix.to_string()
                };
                if is_named {
                    for &vid in n.get_list_field("Variables") {
                        let vn = self.db.node(vid);
                        if vn.object_type() == UhdmObjectType::ArrayVar
                            || vn.get_ref_field("Expr").is_some()
                        {
                            continue;
                        }
                        if let Some(name) = vn.get_string_field("VpiName") {
                            let full = format!("{bprefix}{name}");
                            let (w, s, rl, rr) = self.decl_width_signed_range(vid);
                            let attrs = self.extract_attrs(vid);
                            self.record_struct_fields(&full, vid);
                            self.register_signal(
                                full,
                                w,
                                s,
                                "internal".to_string(),
                                None,
                                attrs,
                                false,
                                rl,
                                rr,
                            );
                        }
                    }
                }
                for &s in n.get_list_field("Stmts") {
                    self.collect_decls_stmt(s, &bprefix);
                }
            }
            UhdmObjectType::EventControl | UhdmObjectType::DelayControl => {
                if let Some(s) = n.get_ref_field("Stmt") {
                    self.collect_decls_stmt(s, prefix);
                }
            }
            UhdmObjectType::IfStmt | UhdmObjectType::IfElse => {
                if let Some(s) = n.get_ref_field("VpiStmt").or_else(|| n.get_ref_field("Stmt")) {
                    self.collect_decls_stmt(s, prefix);
                }
                if let Some(s) = n.get_ref_field("VpiElseStmt").or_else(|| n.get_ref_field("Else_stmt")) {
                    self.collect_decls_stmt(s, prefix);
                }
            }
            UhdmObjectType::CaseStmt => {
                for &ci_id in n.get_list_field("Case_items") {
                    if let Some(s) = self.db.node(ci_id).get_ref_field("Stmt").or_else(|| self.db.node(ci_id).get_ref_field("VpiStmt")) {
                        self.collect_decls_stmt(s, prefix);
                    }
                }
            }
            UhdmObjectType::ForStmt | UhdmObjectType::Repeat | UhdmObjectType::WhileStmt => {
                if let Some(s) = n.get_ref_field("VpiStmt").or_else(|| n.get_ref_field("Stmt")) {
                    self.collect_decls_stmt(s, prefix);
                }
            }
            _ => {}
        }
    }

    fn extract_array_var_meta(&self, vid: UhdmNodeId) -> (u32, bool, u32, i32) {
        let vn = self.db.node(vid);
        let mut dw = 1u32;
        let mut signed = vn.get_bool_field("VpiSigned");
        let mut depth = 1u32;
        let mut lo_idx = 0i32;

        if let Some(raw_ts_id) = vn.get_ref_field("Typespec") {
            let ts_id = self.unwrap_typespec(raw_ts_id);
            let ts = self.db.node(ts_id);
            if ts.object_type() == UhdmObjectType::ArrayTypespec {
                if let Some(ets) = ts.get_ref_field("Elem_typespec") {
                    let (ew, es, _, _) = self.typespec_width_signed_range(self.unwrap_typespec(ets));
                    dw = ew;
                    signed = signed || es;
                }
                let (rl, rr) = self.extract_single_range(ts.get_list_field("Ranges"));
                if let (Some(l), Some(r)) = (rl, rr) {
                    depth = ((l - r).unsigned_abs() as u32) + 1;
                    lo_idx = l.min(r) as i32;
                }
            } else {
                let (ew, es, _, _) = self.typespec_width_signed_range(ts_id);
                dw = ew;
                signed = signed || es;
            }
        } else if let Some(&elem_id) = vn.get_list_field("Variables").first() {
            let (ew, es, _, _) = self.decl_width_signed_range(elem_id);
            dw = ew;
            signed = signed || es;
        }
        let ranges = vn.get_list_field("Ranges");
        if !ranges.is_empty() {
            let (rl, rr) = self.extract_single_range(ranges);
            if let (Some(l), Some(r)) = (rl, rr) {
                depth = ((l - r).unsigned_abs() as u32) + 1;
                lo_idx = l.min(r) as i32;
            }
        }
        (dw.max(1), signed, depth.max(1), lo_idx)
    }

    fn emit_cont_assign_or_mem_copy(&mut self, lhs: Expr, rhs: Expr, loc: String) {
        if let Expr::Ref { name: ref lhs_name, .. } = lhs {
            if let Some(lhs_mm) = self.mem_meta.get(lhs_name).cloned() {
                if let Expr::Ref { name: ref rhs_name, .. } = rhs {
                    if let Some(rhs_mm) = self.mem_meta.get(rhs_name).cloned() {
                        let count = lhs_mm.depth.min(rhs_mm.depth);
                        for i in 0..count {
                            let l_idx = (lhs_mm.low_index + i as i32) as u32;
                            let r_idx = (rhs_mm.low_index + i as i32) as u32;
                            let lhs_elem = Expr::MemSelect {
                                width: lhs_mm.data_width,
                                signed: lhs_mm.signed,
                                value: Box::new(lhs.clone()),
                                selector: Box::new(Expr::Const {
                                    width: 32,
                                    signed: true,
                                    bits: format!("{l_idx:032b}"),
                                    mask_z: None,
                                    mask_xz: None,
                                    fill_bit: None,
                                }),
                            };
                            let rhs_elem = Expr::MemSelect {
                                width: rhs_mm.data_width,
                                signed: rhs_mm.signed,
                                value: Box::new(rhs.clone()),
                                selector: Box::new(Expr::Const {
                                    width: 32,
                                    signed: true,
                                    bits: format!("{r_idx:032b}"),
                                    mask_z: None,
                                    mask_xz: None,
                                    fill_bit: None,
                                }),
                            };
                            self.assigns.push(ContAssign {
                                lhs: lhs_elem,
                                rhs: rhs_elem,
                                loc: loc.clone(),
                            });
                        }
                        return;
                    }
                }
                for i in 0..lhs_mm.depth {
                    let l_idx = (lhs_mm.low_index + i as i32) as u32;
                    let elem_rhs = if rhs.width() >= lhs_mm.depth * lhs_mm.data_width && lhs_mm.depth > 1 {
                        let lo = (i as u32) * lhs_mm.data_width;
                        let hi = lo + lhs_mm.data_width - 1;
                        Expr::RangeSelect {
                            width: lhs_mm.data_width,
                            signed: rhs.is_signed(),
                            value: Box::new(rhs.clone()),
                            sel_kind: "simple".to_string(),
                            left_const: Some(hi as i64),
                            right_const: Some(lo as i64),
                            left: None,
                            right: None,
                            range_left: Some((rhs.width() as i64) - 1),
                            range_right: Some(0),
                        }
                    } else {
                        rhs.clone()
                    };
                    let lhs_elem = Expr::MemSelect {
                        width: lhs_mm.data_width,
                        signed: lhs_mm.signed,
                        value: Box::new(lhs.clone()),
                        selector: Box::new(Expr::Const {
                            width: 32,
                            signed: true,
                            bits: format!("{l_idx:032b}"),
                            mask_z: None,
                            mask_xz: None,
                            fill_bit: None,
                        }),
                    };
                    self.assigns.push(ContAssign {
                        lhs: lhs_elem,
                        rhs: elem_rhs,
                        loc: loc.clone(),
                    });
                }
                return;
            }
        }
        if let Expr::Ref { name: ref rhs_name, .. } = rhs {
            if let Some(rhs_mm) = self.mem_meta.get(rhs_name).cloned() {
                let total_w = rhs_mm.depth * rhs_mm.data_width;
                let elems: Vec<Expr> = (0..rhs_mm.depth)
                    .rev()
                    .map(|i| {
                        let r_idx = (rhs_mm.low_index + i as i32) as u32;
                        Expr::MemSelect {
                            width: rhs_mm.data_width,
                            signed: rhs_mm.signed,
                            value: Box::new(rhs.clone()),
                            selector: Box::new(Expr::Const {
                                width: 32,
                                signed: true,
                                bits: format!("{r_idx:032b}"),
                                mask_z: None,
                                mask_xz: None,
                                fill_bit: None,
                            }),
                        }
                    })
                    .collect();
                let mut packed_rhs = if elems.len() == 1 {
                    elems.into_iter().next().unwrap()
                } else {
                    Expr::Concat {
                        width: total_w.max(1),
                        signed: false,
                        operands: elems,
                    }
                };
                let lhs_w = lhs.width();
                if packed_rhs.width() != lhs_w && lhs_w > 0 {
                    packed_rhs = Expr::Conv {
                        width: lhs_w,
                        signed: rhs_mm.signed,
                        operand: Box::new(packed_rhs),
                    };
                }
                self.assigns.push(ContAssign {
                    lhs,
                    rhs: packed_rhs,
                    loc,
                });
                return;
            }
        }
        self.assigns.push(ContAssign { lhs, rhs, loc });
    }

    fn lower_body_module(&mut self, mod_id: UhdmNodeId, prefix: &str) {
        self.lower_body_scope(mod_id, prefix);
    }

    fn lower_body_scope(&mut self, scope_id: UhdmNodeId, prefix: &str) {
        let node = self.db.node(scope_id);

        // Continuous assignments
        for &ca_id in node.get_list_field("Cont_assigns") {
            let can = self.db.node(ca_id);
            if let (Some(lhs_id), Some(rhs_id)) = (can.get_ref_field("Lhs"), can.get_ref_field("Rhs")) {
                let lhs = self.lower_expr(lhs_id, prefix);
                if self.expr_refs_skipped_var(&lhs) {
                    continue;
                }
                let mut rhs = self.lower_expr(rhs_id, prefix);
                propagate_context_width(&mut rhs, lhs.width());
                if rhs.width() != lhs.width() && lhs.width() > 0 {
                    let rhs_signed = rhs.is_signed();
                    rhs = Expr::Conv {
                        width: lhs.width(),
                        signed: rhs_signed,
                        operand: Box::new(rhs),
                    };
                }
                self.emit_cont_assign_or_mem_copy(lhs, rhs, self.loc_str(ca_id));
            }
        }

        // Processes (`always`, `always_comb`, `always_ff`, `always_latch`, `initial`)
        for &proc_id in node.get_list_field("Process") {
            let pn = self.db.node(proc_id);
            let kind = match pn.object_type() {
                UhdmObjectType::Initial => "initial",
                UhdmObjectType::FinalStmt => continue,
                UhdmObjectType::Always => match pn.get_int_field("VpiAlwaysType").unwrap_or(0) as i32 {
                    VPI_ALWAYS_COMB => "always_comb",
                    VPI_ALWAYS_FF => "always_ff",
                    VPI_ALWAYS_LATCH => "always_latch",
                    _ => "always",
                },
                _ => continue,
            };
            if let Some(stmt_id) = pn.get_ref_field("Stmt") {
                let body = self.lower_stmt(stmt_id, prefix);
                self.processes.push(ProcessDecl {
                    kind: kind.to_string(),
                    body,
                });
            }
        }

        // Concurrent SVA assertions (`assert property`, `assume property`, `cover property`, `restrict property`)
        for &aid in node.get_list_field("Assertions") {
            let body = self.lower_concurrent_assert(aid, prefix);
            self.processes.push(ProcessDecl {
                kind: "always".to_string(),
                body,
            });
        }

        // Generate scopes
        for &gid in node.get_list_field("Gen_scopes") {
            let gname = self
                .db
                .node(gid)
                .get_string_field("VpiName")
                .unwrap_or("gen");
            let gprefix = if gname.is_empty() {
                prefix.to_string()
            } else {
                format!("{prefix}{gname}.")
            };
            self.lower_body_scope(gid, &gprefix);
        }
        for &gaid in node.get_list_field("Gen_scope_arrays") {
            let gan = self.db.node(gaid);
            let ganame = gan.get_string_field("VpiName").unwrap_or("gen");
            for (idx, &gid) in gan.get_list_field("Gen_scopes").iter().enumerate() {
                let gname = self
                    .db
                    .node(gid)
                    .get_string_field("VpiName")
                    .unwrap_or("");
                let seg = if gname.is_empty() {
                    format!("{ganame}[{idx}]")
                } else {
                    gname.to_string()
                };
                self.lower_body_scope(gid, &format!("{prefix}{seg}."));
            }
        }

        // Child module instances + port connections
        for &cid in node.get_list_field("Modules") {
            let cn = self.db.node(cid);
            let cname = cn.get_string_field("VpiName").unwrap_or("inst");
            let child_prefix = format!("{prefix}{cname}.");

            for &port_id in cn.get_list_field("Ports") {
                let pn = self.db.node(port_id);
                let Some(high_id) = pn.get_ref_field("High_conn") else {
                    continue;
                };
                let port_name = pn.get_string_field("VpiName").unwrap_or("");
                let low_expr = if let Some(low_id) = pn.get_ref_field("Low_conn") {
                    self.lower_expr(low_id, &child_prefix)
                } else {
                    let full = format!("{child_prefix}{port_name}");
                    let meta = self.sig_meta.get(&full).cloned().unwrap_or(SigMeta {
                        width: 1,
                        signed: false,
                        range_left: None,
                        range_right: None,
                    });
                    Expr::Ref {
                        name: full,
                        width: meta.width,
                        signed: meta.signed,
                    }
                };
                let high_expr = self.lower_expr(high_id, prefix);
                let dir = pn.get_int_field("VpiDirection").unwrap_or(VPI_INPUT as i64) as i32;
                let loc = self.loc_str(port_id);
                match dir {
                    VPI_OUTPUT => {
                        self.emit_cont_assign_or_mem_copy(high_expr, low_expr, loc);
                    }
                    VPI_INOUT if self.child_drives_signal(cid, port_name) => {
                        self.emit_cont_assign_or_mem_copy(high_expr, low_expr, loc);
                    }
                    _ => {
                        self.emit_cont_assign_or_mem_copy(low_expr, high_expr, loc);
                    }
                }
            }

            self.lower_body_module(cid, &child_prefix);
        }
    }

    fn expr_mentions_signal(&self, id: UhdmNodeId, target: &str) -> bool {
        let n = self.db.node(id);
        match n.object_type() {
            UhdmObjectType::HierPath => n.get_string_field("VpiFullName") == Some(target),
            UhdmObjectType::Operation => n
                .get_list_field("Operands")
                .iter()
                .any(|&op| self.expr_mentions_signal(op, target)),
            UhdmObjectType::BitSelect
            | UhdmObjectType::PartSelect
            | UhdmObjectType::IndexedPartSelect => {
                n.get_string_field("VpiName") == Some(target)
                    || n.get_ref_field("Actual_group")
                        .is_some_and(|ag| self.expr_mentions_signal(ag, target))
            }
            _ => n.get_string_field("VpiName") == Some(target),
        }
    }

    fn stmt_drives_signal(&self, stmt_id: UhdmNodeId, target: &str) -> bool {
        let n = self.db.node(stmt_id);
        match n.object_type() {
            UhdmObjectType::Assignment => n
                .get_ref_field("Lhs")
                .is_some_and(|l| self.expr_mentions_signal(l, target)),
            UhdmObjectType::Begin | UhdmObjectType::NamedBegin => n
                .get_list_field("Stmts")
                .iter()
                .any(|&s| self.stmt_drives_signal(s, target)),
            UhdmObjectType::EventControl
            | UhdmObjectType::DelayControl
            | UhdmObjectType::ForStmt
            | UhdmObjectType::Repeat => n
                .get_ref_field("VpiStmt")
                .or_else(|| n.get_ref_field("Stmt"))
                .is_some_and(|s| self.stmt_drives_signal(s, target)),
            UhdmObjectType::IfStmt | UhdmObjectType::IfElse => {
                n.get_ref_field("VpiStmt")
                    .or_else(|| n.get_ref_field("Stmt"))
                    .is_some_and(|s| self.stmt_drives_signal(s, target))
                    || n.get_ref_field("VpiElseStmt")
                        .or_else(|| n.get_ref_field("Else_stmt"))
                        .is_some_and(|s| self.stmt_drives_signal(s, target))
            }
            UhdmObjectType::CaseStmt => n.get_list_field("Case_items").iter().any(|&ci| {
                let cin = self.db.node(ci);
                cin.get_ref_field("Stmt")
                    .or_else(|| cin.get_ref_field("VpiStmt"))
                    .is_some_and(|s| self.stmt_drives_signal(s, target))
            }),
            _ => false,
        }
    }

    fn child_drives_signal(&self, scope_id: UhdmNodeId, port_name: &str) -> bool {
        let node = self.db.node(scope_id);
        for &ca_id in node.get_list_field("Cont_assigns") {
            if let Some(lhs_id) = self.db.node(ca_id).get_ref_field("Lhs") {
                if self.expr_mentions_signal(lhs_id, port_name) {
                    return true;
                }
            }
        }
        for &proc_id in node.get_list_field("Process") {
            let pn = self.db.node(proc_id);
            if matches!(
                pn.object_type(),
                UhdmObjectType::Always | UhdmObjectType::Initial
            ) {
                if let Some(stmt_id) = pn.get_ref_field("Stmt") {
                    if self.stmt_drives_signal(stmt_id, port_name) {
                        return true;
                    }
                }
            }
        }
        for &gid in node.get_list_field("Gen_scopes") {
            if self.child_drives_signal(gid, port_name) {
                return true;
            }
        }
        for &gaid in node.get_list_field("Gen_scope_arrays") {
            for &gid in self.db.node(gaid).get_list_field("Gen_scopes") {
                if self.child_drives_signal(gid, port_name) {
                    return true;
                }
            }
        }
        for &gc_id in node.get_list_field("Modules") {
            for &p_id in self.db.node(gc_id).get_list_field("Ports") {
                let pn = self.db.node(p_id);
                let Some(high_id) = pn.get_ref_field("High_conn") else {
                    continue;
                };
                if !self.expr_mentions_signal(high_id, port_name) {
                    continue;
                }
                let pdir = pn.get_int_field("VpiDirection").unwrap_or(VPI_INPUT as i64) as i32;
                if pdir == VPI_OUTPUT {
                    return true;
                }
                if pdir == VPI_INOUT {
                    if let Some(gp_name) = pn.get_string_field("VpiName") {
                        if self.child_drives_signal(gc_id, gp_name) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    fn resolve_signal_name(&self, raw_name: &str, prefix: &str) -> String {
        if self.local_scope_vars.iter().any(|v| v == raw_name) {
            return raw_name.to_string();
        }
        let candidate = format!("{prefix}{raw_name}");
        if self.sig_meta.contains_key(&candidate) || self.mem_meta.contains_key(&candidate) {
            return candidate;
        }
        // Walk up enclosing scope prefixes (for signals referenced inside generate blocks)
        let mut cur = prefix.trim_end_matches('.');
        while !cur.is_empty() {
            if let Some(dot) = cur.rfind('.') {
                cur = &cur[..dot];
                let up = format!("{cur}.{raw_name}");
                if self.sig_meta.contains_key(&up) || self.mem_meta.contains_key(&up) {
                    return up;
                }
            } else {
                break;
            }
        }
        if self.sig_meta.contains_key(raw_name) || self.mem_meta.contains_key(raw_name) {
            return raw_name.to_string();
        }
        // `$root.<top>.<path>` / `<top>.<path>` hierarchical references resolve relative to the top module.
        let trimmed = raw_name.strip_prefix("$root.").unwrap_or(raw_name);
        if self.sig_meta.contains_key(trimmed) || self.mem_meta.contains_key(trimmed) {
            return trimmed.to_string();
        }
        if let Some(rel) = trimmed.strip_prefix(&format!("{}.", self.top_name)) {
            if self.sig_meta.contains_key(rel) || self.mem_meta.contains_key(rel) {
                return rel.to_string();
            }
        }
        // Fallback: keep raw_name for function-local variables / loop variables
        raw_name.to_string()
    }

    fn resolve_param(&self, raw_name: &str, prefix: &str) -> Option<(u32, bool, String)> {
        let candidate = format!("{prefix}{raw_name}");
        if let Some(p) = self.params.get(&candidate) {
            return Some(p.clone());
        }
        let mut cur = prefix.trim_end_matches('.');
        while !cur.is_empty() {
            if let Some(dot) = cur.rfind('.') {
                cur = &cur[..dot];
                if let Some(p) = self.params.get(&format!("{cur}.{raw_name}")) {
                    return Some(p.clone());
                }
            } else {
                break;
            }
        }
        self.params.get(raw_name).cloned()
    }

    fn lower_stmt(&mut self, id: UhdmNodeId, prefix: &str) -> Stmt {
        let n = self.db.node(id);
        let loc = self.loc_str(id);
        match n.object_type() {
            UhdmObjectType::NullStmt => Stmt::Empty,
            UhdmObjectType::Begin | UhdmObjectType::NamedBegin => {
                let label = n
                    .get_string_field("VpiName")
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
                let bprefix = match &label {
                    Some(bname) => format!("{prefix}{bname}."),
                    None => prefix.to_string(),
                };
                let saved_local_vars = self.local_scope_vars.len();
                let saved_local_arrays = self.local_array_meta.len();
                let mut saved_local_structs: Vec<(
                    String,
                    Option<HashMap<String, (u32, u32)>>,
                    Option<SigMeta>,
                )> = Vec::new();
                let mut items = Vec::new();
                for &vid in n.get_list_field("Variables") {
                    let vn = self.db.node(vid);
                    let Some(vname) = vn.get_string_field("VpiName") else {
                        continue;
                    };
                    let full = format!("{bprefix}{vname}");
                    if vn.object_type() == UhdmObjectType::ArrayVar {
                        let (dw, signed, depth, lo_idx) = self.extract_array_var_meta(vid);
                        self.local_scope_vars.push(vname.to_string());
                        self.local_array_meta.push((
                            vname.to_string(),
                            MemMeta {
                                data_width: dw,
                                signed,
                                depth,
                                low_index: lo_idx,
                            },
                        ));
                        items.push(Stmt::VarDecl {
                            name: vname.to_string(),
                            width: dw,
                            signed,
                            init: None,
                        });
                    } else if self.sig_meta.contains_key(&full) {
                        if let Some(init_id) = vn.get_ref_field("Expr") {
                            let meta = self.sig_meta[&full].clone();
                            let mut rhs = self.lower_expr(init_id, &bprefix);
                            propagate_context_width(&mut rhs, meta.width);
                            items.push(Stmt::Assign {
                                loc: loc.clone(),
                                lhs: Expr::Ref {
                                    name: full,
                                    width: meta.width,
                                    signed: meta.signed,
                                },
                                rhs,
                            });
                        }
                    } else {
                        let (w, signed, _, _) = self.decl_width_signed_range(vid);
                        let init = vn.get_ref_field("Expr").map(|init_id| {
                            let mut e = self.lower_expr(init_id, &bprefix);
                            propagate_context_width(&mut e, w);
                            e
                        });
                        saved_local_structs.push((
                            vname.to_string(),
                            self.struct_fields.get(vname).cloned(),
                            self.sig_meta.get(vname).cloned(),
                        ));
                        self.record_struct_fields(vname, vid);
                        self.sig_meta.insert(
                            vname.to_string(),
                            SigMeta {
                                width: w.max(1),
                                signed,
                                range_left: Some((w.max(1) as i64) - 1),
                                range_right: Some(0),
                            },
                        );
                        self.local_scope_vars.push(vname.to_string());
                        items.push(Stmt::VarDecl {
                            name: vname.to_string(),
                            width: w,
                            signed,
                            init,
                        });
                    }
                }
                for &s in n.get_list_field("Stmts") {
                    items.push(self.lower_stmt(s, &bprefix));
                }
                self.local_scope_vars.truncate(saved_local_vars);
                self.local_array_meta.truncate(saved_local_arrays);
                for (nm, prev_fields, prev_meta) in saved_local_structs.into_iter().rev() {
                    if let Some(f) = prev_fields {
                        self.struct_fields.insert(nm.clone(), f);
                    } else {
                        self.struct_fields.remove(&nm);
                    }
                    if let Some(m) = prev_meta {
                        self.sig_meta.insert(nm, m);
                    } else {
                        self.sig_meta.remove(&nm);
                    }
                }
                Stmt::Block { label, items }
            }
            UhdmObjectType::EventControl => {
                let timing = if let Some(cond_id) = n.get_ref_field("VpiCondition") {
                    self.lower_timing(cond_id, prefix)
                } else {
                    TimingJson::Implicit
                };
                let body = n
                    .get_ref_field("Stmt")
                    .map(|s| self.lower_stmt(s, prefix))
                    .unwrap_or(Stmt::Empty);
                Stmt::Timed {
                    timing: Box::new(timing),
                    body: Box::new(body),
                }
            }
            UhdmObjectType::DelayControl => n
                .get_ref_field("Stmt")
                .map(|s| self.lower_stmt(s, prefix))
                .unwrap_or(Stmt::Empty),
            UhdmObjectType::Assignment => {
                let Some(lhs_id) = n.get_ref_field("Lhs") else {
                    return Stmt::Empty;
                };
                let Some(rhs_id) = n.get_ref_field("Rhs") else {
                    return Stmt::Empty;
                };
                let lhs = self.lower_expr(lhs_id, prefix);
                if self.expr_refs_skipped_var(&lhs) {
                    return Stmt::Empty;
                }
                let mut rhs = self.lower_expr(rhs_id, prefix);
                let op_type = n.get_int_field("VpiOpType").unwrap_or(0) as i32;
                if op_type != 0 {
                    let op_name = match op_type {
                        VPI_ADD_OP => Some("Add"),
                        VPI_SUB_OP => Some("Subtract"),
                        VPI_MULT_OP => Some("Multiply"),
                        VPI_DIV_OP => Some("Divide"),
                        VPI_MOD_OP => Some("Mod"),
                        VPI_BIT_AND_OP => Some("BinaryAnd"),
                        VPI_BIT_OR_OP => Some("BinaryOr"),
                        VPI_BIT_XOR_OP => Some("BinaryXor"),
                        VPI_L_SHIFT_OP => Some("LogicalShiftLeft"),
                        VPI_R_SHIFT_OP => Some("LogicalShiftRight"),
                        VPI_ARITH_L_SHIFT_OP => Some("ArithmeticShiftLeft"),
                        VPI_ARITH_R_SHIFT_OP => Some("ArithmeticShiftRight"),
                        _ => None,
                    };
                    if let Some(op) = op_name {
                        let w = lhs.width().max(rhs.width());
                        let is_shift = matches!(
                            op,
                            "LogicalShiftLeft"
                                | "LogicalShiftRight"
                                | "ArithmeticShiftLeft"
                                | "ArithmeticShiftRight"
                        );
                        let res_w = if is_shift { lhs.width() } else { w };
                        let mut left_op = lhs.clone();
                        if !is_shift {
                            propagate_context_width(&mut left_op, res_w);
                            propagate_context_width(&mut rhs, res_w);
                        }
                        rhs = Expr::Binary {
                            op: op.to_string(),
                            width: res_w,
                            signed: lhs.is_signed() && rhs.is_signed(),
                            left: Box::new(left_op),
                            right: Box::new(rhs),
                        };
                    }
                }
                propagate_context_width(&mut rhs, lhs.width());
                if rhs.width() != lhs.width() && lhs.width() > 0 {
                    let rhs_signed = rhs.is_signed();
                    rhs = Expr::Conv {
                        width: lhs.width(),
                        signed: rhs_signed,
                        operand: Box::new(rhs),
                    };
                }
                if n.get_bool_field("VpiBlocking") {
                    Stmt::Assign { loc, lhs, rhs }
                } else {
                    Stmt::Nba { loc, lhs, rhs }
                }
            }
            UhdmObjectType::IfStmt | UhdmObjectType::IfElse => {
                let check = match n.get_int_field("VpiQualifier").unwrap_or(0) as i32 {
                    VPI_UNIQUE_QUALIFIER => "Unique",
                    VPI_PRIORITY_QUALIFIER => "Priority",
                    _ => "",
                };
                let cond = n
                    .get_ref_field("VpiCondition")
                    .map(|c| self.lower_expr(c, prefix))
                    .unwrap_or_else(|| Expr::Const {
                        width: 1,
                        signed: false,
                        bits: "0".to_string(),
                        mask_z: None,
                        mask_xz: None,
                        fill_bit: None,
                    });
                let then = n
                    .get_ref_field("VpiStmt")
                    .or_else(|| n.get_ref_field("Stmt"))
                    .map(|s| self.lower_stmt(s, prefix))
                    .unwrap_or(Stmt::Empty);
                let else_branch = n
                    .get_ref_field("VpiElseStmt")
                    .or_else(|| n.get_ref_field("Else_stmt"))
                    .map(|s| Box::new(self.lower_stmt(s, prefix)));
                Stmt::If {
                    check: check.to_string(),
                    loc,
                    cond,
                    then: Box::new(then),
                    else_branch,
                }
            }
            UhdmObjectType::CaseStmt => {
                let check = match n.get_int_field("VpiQualifier").unwrap_or(0) as i32 {
                    VPI_UNIQUE_QUALIFIER => "Unique",
                    VPI_PRIORITY_QUALIFIER => "Priority",
                    _ => "",
                };
                let case_kind = match n.get_int_field("VpiCaseType").unwrap_or(VPI_CASE_EXACT as i64) as i32 {
                    VPI_CASE_X => "casex",
                    VPI_CASE_Z => "casez",
                    VPI_CASE_INSIDE => "inside",
                    _ => "normal",
                };
                let expr = n
                    .get_ref_field("VpiCondition")
                    .map(|e| self.lower_expr(e, prefix))
                    .unwrap_or_else(|| Expr::Const {
                        width: 1,
                        signed: false,
                        bits: "0".to_string(),
                        mask_z: None,
                        mask_xz: None,
                        fill_bit: None,
                    });
                let sel_w = expr.width();
                let mut items = Vec::new();
                let mut default = None;
                for &ci_id in n.get_list_field("Case_items") {
                    let cin = self.db.node(ci_id);
                    let exprs_ids = cin.get_list_field("VpiExprs");
                    let body = cin
                        .get_ref_field("Stmt")
                        .or_else(|| cin.get_ref_field("VpiStmt"))
                        .map(|s| self.lower_stmt(s, prefix))
                        .unwrap_or(Stmt::Empty);
                    if exprs_ids.is_empty() {
                        default = Some(Box::new(body));
                    } else {
                        let exprs = exprs_ids
                            .iter()
                            .map(|&e| {
                                let mut ex = self.lower_expr(e, prefix);
                                propagate_context_width(&mut ex, sel_w);
                                ex
                            })
                            .collect();
                        items.push(CaseItem { exprs, body });
                    }
                }
                Stmt::Case {
                    check: check.to_string(),
                    loc,
                    case_kind: case_kind.to_string(),
                    expr,
                    items,
                    default,
                }
            }
            UhdmObjectType::ForStmt => {
                let saved_local_vars = self.local_scope_vars.len();
                let init_stmt_id = n
                    .get_ref_field("VpiForInitStmt")
                    .or_else(|| n.get_list_field("VpiForInitStmts").first().copied());
                let (raw_lv, iv) = if let Some(iid) = init_stmt_id {
                    let in_node = self.db.node(iid);
                    let lhs_id = in_node.get_ref_field("Lhs");
                    let raw = lhs_id
                        .and_then(|l| self.db.node(l).get_string_field("VpiName"))
                        .map(|s| s.to_string());
                    let iv = in_node.get_ref_field("Rhs").map(|r| self.lower_expr(r, prefix));
                    if let Some(ref rname) = raw {
                        let declared_by_for = n.get_list_field("Variables").iter().any(|&vid| {
                            self.db.node(vid).get_string_field("VpiName") == Some(rname.as_str())
                        }) || lhs_id
                            .and_then(|l| self.db.node(l).get_ref_field("Actual_group"))
                            .and_then(|ag| self.db.node(ag).parent)
                            == Some(id)
                            || !self.sig_meta.contains_key(&format!("{prefix}{rname}"));
                        if declared_by_for {
                            self.local_scope_vars.push(rname.clone());
                        }
                    }
                    (raw, iv)
                } else {
                    (None, None)
                };
                let loop_var = raw_lv.as_deref().map(|s| self.resolve_signal_name(s, prefix));
                let init = iv;
                let stop = n
                    .get_ref_field("VpiCondition")
                    .map(|c| self.lower_expr(c, prefix));
                let inc_stmt_id = n
                    .get_ref_field("VpiForIncStmt")
                    .or_else(|| n.get_list_field("VpiForIncStmts").first().copied());
                let step = inc_stmt_id.and_then(|sid| {
                    let sn = self.db.node(sid);
                    if sn.object_type() == UhdmObjectType::Assignment {
                        let lhs = sn.get_ref_field("Lhs")?;
                        let rhs = sn.get_ref_field("Rhs")?;
                        let l = self.lower_expr(lhs, prefix);
                        let mut r = self.lower_expr(rhs, prefix);
                        if let Some(op_code) = sn.get_int_field("VpiOpType") {
                            let bin_op = match op_code as i32 {
                                VPI_ADD_OP => Some("Add"),
                                VPI_SUB_OP => Some("Subtract"),
                                VPI_MULT_OP => Some("Multiply"),
                                VPI_DIV_OP => Some("Divide"),
                                VPI_MOD_OP => Some("Mod"),
                                VPI_BIT_AND_OP => Some("BinaryAnd"),
                                VPI_BIT_OR_OP => Some("BinaryOr"),
                                VPI_BIT_XOR_OP => Some("BinaryXor"),
                                VPI_L_SHIFT_OP => Some("LogicalShiftLeft"),
                                VPI_R_SHIFT_OP => Some("LogicalShiftRight"),
                                VPI_ARITH_L_SHIFT_OP => Some("ArithmeticShiftLeft"),
                                VPI_ARITH_R_SHIFT_OP => Some("ArithmeticShiftRight"),
                                _ => None,
                            };
                            if let Some(op) = bin_op {
                                let w = l.width().max(r.width());
                                r = Expr::Binary {
                                    op: op.to_string(),
                                    width: w,
                                    signed: l.is_signed() && r.is_signed(),
                                    left: Box::new(l.clone()),
                                    right: Box::new(r),
                                };
                            }
                        }
                        Some(Expr::AssignExpr {
                            width: l.width(),
                            signed: l.is_signed(),
                            lhs: Box::new(l),
                            rhs: Box::new(r),
                        })
                    } else {
                        Some(self.lower_expr(sid, prefix))
                    }
                });
                let body = n
                    .get_ref_field("VpiStmt")
                    .or_else(|| n.get_ref_field("Stmt"))
                    .map(|s| Box::new(self.lower_stmt(s, prefix)));
                self.local_scope_vars.truncate(saved_local_vars);
                Stmt::ForLoop {
                    loc,
                    loop_var,
                    init,
                    stop,
                    step,
                    body,
                }
            }
            UhdmObjectType::Repeat => {
                let count = n
                    .get_ref_field("VpiCondition")
                    .and_then(|c| self.eval_const_i64(c))
                    .unwrap_or(0)
                    .max(0) as u64;
                let body = n
                    .get_ref_field("VpiStmt")
                    .or_else(|| n.get_ref_field("Stmt"))
                    .map(|s| self.lower_stmt(s, prefix))
                    .unwrap_or(Stmt::Empty);
                Stmt::RepeatLoop {
                    count,
                    body: Box::new(body),
                }
            }
            UhdmObjectType::ReturnStmt => {
                let expr = n
                    .get_ref_field("VpiCondition")
                    .or_else(|| n.get_ref_field("Expr"))
                    .map(|e| self.lower_expr(e, prefix));
                Stmt::Return { expr }
            }
            UhdmObjectType::ImmediateAssert
            | UhdmObjectType::ImmediateAssume
            | UhdmObjectType::ImmediateCover => {
                let assert_kind = match n.object_type() {
                    UhdmObjectType::ImmediateAssert => "assert",
                    UhdmObjectType::ImmediateAssume => "assume",
                    _ => "cover",
                };
                let cond = n
                    .get_ref_field("Expr")
                    .or_else(|| n.get_ref_field("VpiCondition"))
                    .map(|e| self.lower_expr(e, prefix))
                    .unwrap_or_else(|| Expr::Const {
                        width: 1,
                        signed: false,
                        bits: "1".to_string(),
                        mask_z: None,
                        mask_xz: None,
                        fill_bit: None,
                    });
                let stmt = Stmt::ImmediateAssert {
                    assert_kind: assert_kind.to_string(),
                    cond,
                    loc,
                };
                if let Some(lbl) = n.get_string_field("VpiName").filter(|s| !s.is_empty()) {
                    Stmt::Block {
                        label: Some(lbl.to_string()),
                        items: vec![stmt],
                    }
                } else {
                    stmt
                }
            }
            UhdmObjectType::AssertStmt
            | UhdmObjectType::Assume
            | UhdmObjectType::Cover
            | UhdmObjectType::Restrict => self.lower_concurrent_assert(id, prefix),
            UhdmObjectType::SysTaskCall
            | UhdmObjectType::SysFuncCall
            | UhdmObjectType::TaskCall
            | UhdmObjectType::MethodTaskCall => Stmt::Empty,
            _ => Stmt::Unsupported { loc },
        }
    }

    fn lower_concurrent_assert(&mut self, id: UhdmNodeId, prefix: &str) -> Stmt {
        let n = self.db.node(id);
        let loc = self.loc_str(id);
        let label = n
            .get_string_field("VpiName")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let assert_kind = match n.object_type() {
            UhdmObjectType::AssertStmt => "assert",
            UhdmObjectType::Assume | UhdmObjectType::Restrict => "assume",
            _ => "cover",
        };
        let prop = n
            .get_ref_field("VpiProperty")
            .map(|pid| self.lower_assertion_expr(pid, prefix))
            .unwrap_or(AssertionExpr::Unsupported);
        let stmt = Stmt::ConcurrentAssert {
            assert_kind: assert_kind.to_string(),
            prop,
            loc,
        };
        if let Some(lbl) = label {
            Stmt::Block {
                label: Some(lbl),
                items: vec![stmt],
            }
        } else {
            stmt
        }
    }

    fn eval_sva_bound(&mut self, id: UhdmNodeId, prefix: &str) -> Option<u64> {
        let n = self.db.node(id);
        if n.object_type() == UhdmObjectType::Constant {
            if n.get_string_field("VpiDecompile") == Some("$")
                || n.get_string_field("VpiValue") == Some("STRING:$")
            {
                return None;
            }
        }
        self.eval_const_i64_in_scope(id, prefix)
            .map(|v| v.max(0) as u64)
    }

    fn extract_sva_range(&mut self, id: UhdmNodeId, prefix: &str) -> (u64, Option<u64>) {
        let n = self.db.node(id);
        if n.object_type() == UhdmObjectType::Range {
            let lo = n
                .get_ref_field("Left_expr")
                .and_then(|l| self.eval_sva_bound(l, prefix))
                .unwrap_or(0);
            let hi = n
                .get_ref_field("Right_expr")
                .and_then(|r| self.eval_sva_bound(r, prefix));
            return (lo, hi);
        }
        let v = self.eval_sva_bound(id, prefix).unwrap_or(0);
        (v, Some(v))
    }

    fn flatten_cycle_delay(&mut self, id: UhdmNodeId, prefix: &str, out: &mut Vec<SeqElement>) {
        let n = self.db.node(id);
        if n.object_type() == UhdmObjectType::Operation
            && n.get_int_field("VpiOpType") == Some(VPI_CYCLE_DELAY_OP as i64)
        {
            let ops = n.get_list_field("Operands").to_vec();
            if ops.len() == 3 {
                // `lhs ##[lo:hi] rhs`
                let lhs_id = ops[0];
                let rng_id = ops[1];
                let rhs_id = ops[2];
                let lhs_n = self.db.node(lhs_id);
                if lhs_n.object_type() == UhdmObjectType::Operation
                    && lhs_n.get_int_field("VpiOpType") == Some(VPI_CYCLE_DELAY_OP as i64)
                {
                    self.flatten_cycle_delay(lhs_id, prefix, out);
                } else {
                    let lhs_expr = self.lower_assertion_expr(lhs_id, prefix);
                    out.push(SeqElement {
                        delay_min: 0,
                        delay_max: Some(0),
                        expr: lhs_expr,
                    });
                }
                let (d_min, d_max) = self.extract_sva_range(rng_id, prefix);
                let rhs_expr = self.lower_assertion_expr(rhs_id, prefix);
                out.push(SeqElement {
                    delay_min: d_min,
                    delay_max: d_max,
                    expr: rhs_expr,
                });
                return;
            } else if ops.len() == 2 {
                // Leading `##[lo:hi] rhs`
                let (d_min, d_max) = self.extract_sva_range(ops[0], prefix);
                let rhs_expr = self.lower_assertion_expr(ops[1], prefix);
                out.push(SeqElement {
                    delay_min: d_min,
                    delay_max: d_max,
                    expr: rhs_expr,
                });
                return;
            }
        }
        let expr = self.lower_assertion_expr(id, prefix);
        out.push(SeqElement {
            delay_min: 0,
            delay_max: Some(0),
            expr,
        });
    }

    fn lower_assertion_expr(&mut self, id: UhdmNodeId, prefix: &str) -> AssertionExpr {
        let n = self.db.node(id);
        match n.object_type() {
            UhdmObjectType::PropertySpec => {
                let mut inner = n
                    .get_ref_field("VpiPropertyExpr")
                    .map(|p| self.lower_assertion_expr(p, prefix))
                    .unwrap_or(AssertionExpr::Unsupported);
                if let Some(dis_id) = n.get_ref_field("VpiDisableCondition") {
                    let cond = self.lower_expr(dis_id, prefix);
                    inner = AssertionExpr::DisableIff {
                        cond,
                        expr: Box::new(inner),
                    };
                }
                if let Some(clk_id) = n.get_ref_field("VpiClockingEvent") {
                    let cn = self.db.node(clk_id);
                    let timing = cn
                        .get_ref_field("VpiCondition")
                        .map(|cid| self.lower_timing(cid, prefix))
                        .unwrap_or_else(|| self.lower_timing(clk_id, prefix));
                    inner = AssertionExpr::Clocking {
                        clocking: timing,
                        expr: Box::new(inner),
                    };
                }
                inner
            }
            UhdmObjectType::ClockedProperty => {
                let inner = n
                    .get_ref_field("VpiPropertyExpr")
                    .map(|p| self.lower_assertion_expr(p, prefix))
                    .unwrap_or(AssertionExpr::Unsupported);
                if let Some(clk_id) = n.get_ref_field("VpiClockingEvent") {
                    let cn = self.db.node(clk_id);
                    let timing = cn
                        .get_ref_field("VpiCondition")
                        .map(|cid| self.lower_timing(cid, prefix))
                        .unwrap_or_else(|| self.lower_timing(clk_id, prefix));
                    AssertionExpr::Clocking {
                        clocking: timing,
                        expr: Box::new(inner),
                    }
                } else {
                    inner
                }
            }
            UhdmObjectType::FuncCall
                if !n
                    .get_string_field("VpiName")
                    .map(|nm| nm.starts_with('$') || self.funcs.contains_key(nm))
                    .unwrap_or(false) =>
            {
                // Unresolvable (e.g. cross-module property/sequence) instance: not lowerable.
                AssertionExpr::Unsupported
            }
            UhdmObjectType::PropertyInst => {
                if let Some(pdecl_id) = n.get_ref_field("Property_decl") {
                    if let Some(pspec_id) = self.db.node(pdecl_id).get_ref_field("Property_spec") {
                        return self.lower_assertion_expr(pspec_id, prefix);
                    }
                }
                AssertionExpr::Unsupported
            }
            UhdmObjectType::SequenceInst => {
                if let Some(sdecl_id) = n.get_ref_field("Sequence_decl") {
                    if let Some(seq_id) = self
                        .db
                        .node(sdecl_id)
                        .get_ref_field("Sequence_expr_multiclock_group")
                    {
                        return self.lower_assertion_expr(seq_id, prefix);
                    }
                }
                AssertionExpr::Unsupported
            }
            UhdmObjectType::Operation => {
                let op = n.get_int_field("VpiOpType").unwrap_or(0) as i32;
                let ops = n.get_list_field("Operands").to_vec();
                match op {
                    VPI_OVERLAP_IMPLY_OP
                    | VPI_NON_OVERLAP_IMPLY_OP
                    | VPI_OVERLAP_FOLLOWED_BY_OP
                    | VPI_NON_OVERLAP_FOLLOWED_BY_OP
                    | VPI_IMPLY_OP
                    | VPI_IFF_OP
                    | VPI_UNTIL_OP
                    | VPI_S_UNTIL_OP
                    | VPI_UNTIL_WITH_OP
                    | VPI_S_UNTIL_WITH_OP
                    | VPI_THROUGHOUT_OP
                    | VPI_INTERSECT_OP
                    | VPI_WITHIN_OP
                    | VPI_ACCEPT_ON_OP
                    | VPI_REJECT_ON_OP
                    | VPI_SYNC_ACCEPT_ON_OP
                    | VPI_SYNC_REJECT_ON_OP
                    | VPI_LOG_AND_OP
                    | VPI_LOG_OR_OP
                        if ops.len() >= 2 =>
                    {
                        let op_name = match op {
                            VPI_OVERLAP_IMPLY_OP => "OverlappedImplication",
                            VPI_NON_OVERLAP_IMPLY_OP => "NonOverlappedImplication",
                            VPI_OVERLAP_FOLLOWED_BY_OP => "OverlappedFollowedBy",
                            VPI_NON_OVERLAP_FOLLOWED_BY_OP => "NonOverlappedFollowedBy",
                            VPI_IMPLY_OP => "Implies",
                            VPI_IFF_OP => "Iff",
                            VPI_UNTIL_OP => "Until",
                            VPI_S_UNTIL_OP => "SUntil",
                            VPI_UNTIL_WITH_OP => "UntilWith",
                            VPI_S_UNTIL_WITH_OP => "SUntilWith",
                            VPI_THROUGHOUT_OP => "Throughout",
                            VPI_INTERSECT_OP => "Intersect",
                            VPI_WITHIN_OP => "Within",
                            VPI_ACCEPT_ON_OP => "AcceptOn",
                            VPI_REJECT_ON_OP => "RejectOn",
                            VPI_SYNC_ACCEPT_ON_OP => "SyncAcceptOn",
                            VPI_SYNC_REJECT_ON_OP => "SyncRejectOn",
                            VPI_LOG_AND_OP => "And",
                            _ => "Or",
                        };
                        let left = self.lower_assertion_expr(ops[0], prefix);
                        let right = self.lower_assertion_expr(ops[1], prefix);
                        AssertionExpr::Binary {
                            op: op_name.to_string(),
                            left: Box::new(left),
                            right: Box::new(right),
                        }
                    }
                    VPI_FIRST_MATCH_OP if !ops.is_empty() => {
                        let inner = self.lower_assertion_expr(ops[0], prefix);
                        AssertionExpr::FirstMatch {
                            expr: Box::new(inner),
                        }
                    }
                    VPI_ALWAYS_OP
                    | VPI_S_ALWAYS_OP
                    | VPI_EVENTUALLY_OP
                    | VPI_S_EVENTUALLY_OP
                    | VPI_NEXTTIME_OP
                    | VPI_S_NEXTTIME_OP
                    | VPI_NOT_OP
                        if !ops.is_empty() =>
                    {
                        let op_name = match op {
                            VPI_ALWAYS_OP => "Always",
                            VPI_S_ALWAYS_OP => "SAlways",
                            VPI_EVENTUALLY_OP => "Eventually",
                            VPI_S_EVENTUALLY_OP => "SEventually",
                            VPI_NEXTTIME_OP => "Nexttime",
                            VPI_S_NEXTTIME_OP => "SNexttime",
                            _ => "Not",
                        };
                        let inner = self.lower_assertion_expr(ops[0], prefix);
                        let (range_min, range_max) = if ops.len() >= 2 {
                            let (lo, hi) = self.extract_sva_range(ops[1], prefix);
                            (Some(lo as u32), hi.map(|v| v as u32))
                        } else {
                            (None, None)
                        };
                        AssertionExpr::Unary {
                            op: op_name.to_string(),
                            expr: Box::new(inner),
                            range_min,
                            range_max,
                        }
                    }
                    VPI_STRONG_OP | VPI_WEAK_OP if !ops.is_empty() => {
                        let inner = self.lower_assertion_expr(ops[0], prefix);
                        AssertionExpr::StrongWeak {
                            expr: Box::new(inner),
                        }
                    }
                    VPI_IF_OP | VPI_IF_ELSE_OP if ops.len() >= 2 => {
                        let cond = self.lower_expr(ops[0], prefix);
                        let if_expr = self.lower_assertion_expr(ops[1], prefix);
                        let else_expr = ops
                            .get(2)
                            .map(|&eid| Box::new(self.lower_assertion_expr(eid, prefix)));
                        AssertionExpr::Conditional {
                            cond,
                            if_expr: Box::new(if_expr),
                            else_expr,
                        }
                    }
                    VPI_CYCLE_DELAY_OP => {
                        let mut elements = Vec::new();
                        self.flatten_cycle_delay(id, prefix, &mut elements);
                        AssertionExpr::SeqConcat { elements }
                    }
                    VPI_CONSEC_REPEAT_OP | VPI_GOTO_REPEAT_OP | VPI_NON_CONSEC_REPEAT_OP
                        if ops.len() >= 2 =>
                    {
                        let kind = match op {
                            VPI_GOTO_REPEAT_OP => "goto",
                            VPI_NON_CONSEC_REPEAT_OP => "nonconsecutive",
                            _ => "consecutive",
                        };
                        let (min, max) = self.extract_sva_range(ops[1], prefix);
                        let rep = SeqRepetition {
                            kind: kind.to_string(),
                            min,
                            max,
                        };
                        let inner = self.lower_assertion_expr(ops[0], prefix);
                        match inner {
                            AssertionExpr::Simple {
                                expr,
                                repetition: None,
                            } => AssertionExpr::Simple {
                                expr,
                                repetition: Some(rep),
                            },
                            other => AssertionExpr::SeqWithMatch {
                                expr: Box::new(other),
                                repetition: Some(rep),
                            },
                        }
                    }
                    _ => AssertionExpr::Simple {
                        expr: self.lower_expr(id, prefix),
                        repetition: None,
                    },
                }
            }
            _ => AssertionExpr::Simple {
                expr: self.lower_expr(id, prefix),
                repetition: None,
            },
        }
    }

    fn lower_timing(&mut self, id: UhdmNodeId, prefix: &str) -> TimingJson {
        let n = self.db.node(id);
        if n.object_type() == UhdmObjectType::Operation {
            let op = n.get_int_field("VpiOpType").unwrap_or(0) as i32;
            let ops = n.get_list_field("Operands");
            match op {
                VPI_EVENT_OR_OP => {
                    let mut events = Vec::new();
                    for &o in ops {
                        match self.lower_timing(o, prefix) {
                            TimingJson::EventList { events: sub } => events.extend(sub),
                            other => events.push(other),
                        }
                    }
                    return TimingJson::EventList { events };
                }
                VPI_POSEDGE_OP => {
                    if let Some(&o) = ops.first() {
                        return TimingJson::SignalEvent {
                            edge: "posedge".to_string(),
                            expr: self.lower_expr(o, prefix),
                        };
                    }
                }
                VPI_NEGEDGE_OP => {
                    if let Some(&o) = ops.first() {
                        return TimingJson::SignalEvent {
                            edge: "negedge".to_string(),
                            expr: self.lower_expr(o, prefix),
                        };
                    }
                }
                VPI_NULL_OP => return TimingJson::Implicit,
                _ => {}
            }
        }
        TimingJson::SignalEvent {
            edge: "none".to_string(),
            expr: self.lower_expr(id, prefix),
        }
    }

    fn lower_expr(&mut self, id: UhdmNodeId, prefix: &str) -> Expr {
        let n = self.db.node(id);
        match n.object_type() {
            UhdmObjectType::Constant => {
                let vstr = n.get_string_field("VpiValue").unwrap_or("INT:0");
                let raw_sz = n.get_int_field("VpiSize");
                let sz = raw_sz.unwrap_or(32).max(1) as u32;
                let signed = self.const_node_signed(id);
                let fill_bit = if raw_sz == Some(-1) {
                    vstr.strip_prefix("BIN:")
                        .or_else(|| vstr.strip_prefix("SCAL:"))
                        .and_then(|s| s.trim().chars().next())
                } else {
                    None
                };
                let (width, is_signed, bits, mask_z, mask_xz) =
                    parse_vpi_value_bits_masked(vstr, sz, signed);
                Expr::Const {
                    width,
                    signed: is_signed,
                    bits,
                    mask_z,
                    mask_xz,
                    fill_bit,
                }
            }
            UhdmObjectType::Parameter => {
                let raw = n.get_string_field("VpiName").unwrap_or("");
                if let Some((w, s, bits)) = self.resolve_param(raw, prefix) {
                    return Expr::Const {
                        width: w,
                        signed: s,
                        bits,
                        mask_z: None,
                        mask_xz: None,
                        fill_bit: None,
                    };
                }
                let vstr = n.get_string_field("VpiValue").unwrap_or("INT:0");
                let sz = n.get_int_field("VpiSize").unwrap_or(32).max(1) as u32;
                let signed = self.const_node_signed(id);
                let (width, is_signed, bits) = parse_vpi_value_bits(vstr, sz, signed);
                Expr::Const {
                    width,
                    signed: is_signed,
                    bits,
                    mask_z: None,
                    mask_xz: None,
                    fill_bit: None,
                }
            }
            UhdmObjectType::RefObj
            | UhdmObjectType::LogicNet
            | UhdmObjectType::LogicVar
            | UhdmObjectType::IntegerVar
            | UhdmObjectType::IntVar
            | UhdmObjectType::BitVar
            | UhdmObjectType::ByteVar
            | UhdmObjectType::ShortIntVar
            | UhdmObjectType::LongIntVar
            | UhdmObjectType::TimeVar
            | UhdmObjectType::EnumVar
            | UhdmObjectType::StructVar
            | UhdmObjectType::UnionVar
            | UhdmObjectType::ArrayVar
            | UhdmObjectType::IoDecl => {
                let raw = n.get_string_field("VpiName").unwrap_or("");
                if let Some(c_expr) = self.try_resolve_nonlocal_param_expr(raw, prefix) {
                    return c_expr;
                }
                let name = self.resolve_signal_name(raw, prefix);
                if let Some(mm) = self.lookup_local_array(&name) {
                    Expr::Ref {
                        name,
                        width: mm.data_width,
                        signed: mm.signed,
                    }
                } else if let Some(meta) = self.sig_meta.get(&name) {
                    Expr::Ref {
                        name,
                        width: meta.width,
                        signed: meta.signed,
                    }
                } else if let Some(mm) = self.mem_meta.get(&name) {
                    Expr::Ref {
                        name,
                        width: mm.data_width,
                        signed: mm.signed,
                    }
                } else if let Some(ag) = n.get_ref_field("Actual_group") {
                    let (w, signed, _, _) = self.decl_width_signed_range(ag);
                    Expr::Ref {
                        name,
                        width: w.max(1),
                        signed,
                    }
                } else if let Some(fm) = self
                    .funcs
                    .get(&format!("{prefix}{raw}"))
                    .or_else(|| self.funcs.get(raw))
                {
                    Expr::Ref {
                        name,
                        width: fm.width.max(1),
                        signed: fm.signed,
                    }
                } else {
                    let (w, signed, _, _) = self.decl_width_signed_range(id);
                    Expr::Ref {
                        name,
                        width: w.max(1),
                        signed,
                    }
                }
            }
            UhdmObjectType::HierPath => {
                let elems = n.get_list_field("Path_elems");
                let joined: Vec<String> = elems
                    .iter()
                    .filter_map(|&e| self.db.node(e).get_string_field("VpiName").map(|s| s.to_string()))
                    .collect();
                // Packed struct member select (supports nested structs like `p.perms.EX` and hierarchical bases like `u_sub.p.valid`)
                if joined.len() >= 2 {
                    for split in 1..joined.len() {
                        let base_raw = joined[..split].join(".");
                        let field_key = joined[split..].join(".");
                        let base = self.resolve_signal_name(&base_raw, prefix);
                        let (resolved_base, field_range) = if let Some(&r) = self
                            .struct_fields
                            .get(&base)
                            .and_then(|fm| fm.get(&field_key))
                        {
                            (base, Some(r))
                        } else if let Some(&r) = self
                            .struct_fields
                            .get(&base_raw)
                            .and_then(|fm| fm.get(&field_key))
                        {
                            (base_raw, Some(r))
                        } else {
                            (base, None)
                        };
                        if let Some((hi, lo)) = field_range {
                            let meta = self.sig_meta.get(&resolved_base).cloned().unwrap_or(SigMeta {
                                width: hi + 1,
                                signed: false,
                                range_left: Some(hi as i64),
                                range_right: Some(0),
                            });
                            return Expr::RangeSelect {
                                width: hi - lo + 1,
                                signed: false,
                                value: Box::new(Expr::Ref {
                                    name: resolved_base,
                                    width: meta.width,
                                    signed: meta.signed,
                                }),
                                sel_kind: "simple".to_string(),
                                left_const: Some(hi as i64),
                                right_const: Some(lo as i64),
                                left: None,
                                right: None,
                                range_left: Some((meta.width as i64) - 1),
                                range_right: Some(0),
                            };
                        }
                    }
                }
                let raw = if joined.is_empty() {
                    n.get_string_field("VpiName").unwrap_or("").to_string()
                } else {
                    joined.join(".")
                };
                let mut name = self.resolve_signal_name(&raw, prefix);
                if !self.sig_meta.contains_key(&name)
                    && !self.mem_meta.contains_key(&name)
                    && joined.len() >= 2
                {
                    // 1. Try generate-block transparent hierarchical resolution: match a signal
                    //    sharing the same root instance and leaf signal name (e.g. `u.gen_blk.sub.sig`).
                    let root = &joined[0];
                    let leaf_suffix = format!(".{}", joined.last().unwrap());
                    let pref_root_dot = format!("{prefix}{root}.");
                    let raw_root_dot = format!("{root}.");
                    let mut matches: Vec<&String> = self
                        .sig_meta
                        .keys()
                        .filter(|k| {
                            (k.starts_with(&pref_root_dot) || k.starts_with(&raw_root_dot))
                                && k.ends_with(&leaf_suffix)
                        })
                        .collect();
                    if matches.len() == 1 {
                        name = matches.pop().unwrap().clone();
                    } else {
                        // 2. Sound over-approximation for unresolved cross-module debug probes
                        //    (e.g. CVA6 `instr_tracer_i` referencing removed `store_buffer_i.valid_i`)
                        //    or interface-array modport refs (`mem_export_veer.veer_iccm_sink` where
                        //    `mem_export_veer[0].*` exists): declare a free symbolic `anyseq` wire.
                        let pref_root_arr = format!("{prefix}{root}[");
                        let raw_root_arr = format!("{root}[");
                        let root_known = self.sig_meta.keys().any(|k| {
                            k.starts_with(&pref_root_dot)
                                || k.starts_with(&raw_root_dot)
                                || k.starts_with(&pref_root_arr)
                                || k.starts_with(&raw_root_arr)
                        });
                        if root_known {
                            let w = n.get_int_field("VpiSize").unwrap_or(1).max(1) as u32;
                            let signed = n.get_bool_field("VpiSigned");
                            self.register_signal(
                                name.clone(),
                                w,
                                signed,
                                "internal".to_string(),
                                None,
                                vec!["anyseq".to_string()],
                                false,
                                None,
                                None,
                            );
                        }
                    }
                }
                let meta = self.sig_meta.get(&name).cloned().unwrap_or(SigMeta {
                    width: n.get_int_field("VpiSize").unwrap_or(1).max(1) as u32,
                    signed: n.get_bool_field("VpiSigned"),
                    range_left: None,
                    range_right: None,
                });
                Expr::Ref {
                    name,
                    width: meta.width,
                    signed: meta.signed,
                }
            }
            UhdmObjectType::BitSelect => {
                let raw_name = n.get_string_field("VpiName").unwrap_or("");
                let base_expr = if let Some(ag) = n.get_ref_field("Actual_group") {
                    let agn = self.db.node(ag);
                    if is_decl_object_type(agn.object_type()) {
                        let bname = agn.get_string_field("VpiName").unwrap_or(raw_name);
                        let resolved = self.resolve_signal_name(bname, prefix);
                        if let Some(mm) = self
                            .lookup_local_array(&resolved)
                            .or_else(|| self.mem_meta.get(&resolved))
                        {
                            Expr::Ref {
                                name: resolved,
                                width: mm.data_width,
                                signed: mm.signed,
                            }
                        } else if let Some(meta) = self.sig_meta.get(&resolved) {
                            Expr::Ref {
                                name: resolved,
                                width: meta.width,
                                signed: meta.signed,
                            }
                        } else {
                            let (w, s, _, _) = self.decl_width_signed_range(ag);
                            Expr::Ref {
                                name: resolved,
                                width: w.max(1),
                                signed: s,
                            }
                        }
                    } else {
                        self.lower_expr(ag, prefix)
                    }
                } else if let Some(c_expr) = self.try_resolve_nonlocal_param_expr(raw_name, prefix) {
                    c_expr
                } else {
                    let resolved = self.resolve_signal_name(raw_name, prefix);
                    if let Some(mm) = self
                        .lookup_local_array(&resolved)
                        .or_else(|| self.mem_meta.get(&resolved))
                    {
                        Expr::Ref {
                            name: resolved,
                            width: mm.data_width,
                            signed: mm.signed,
                        }
                    } else {
                        let meta = self.sig_meta.get(&resolved).cloned().unwrap_or(SigMeta {
                            width: 1,
                            signed: false,
                            range_left: None,
                            range_right: None,
                        });
                        Expr::Ref {
                            name: resolved,
                            width: meta.width,
                            signed: meta.signed,
                        }
                    }
                };
                let selector = n
                    .get_ref_field("VpiIndex")
                    .map(|idx| self.lower_expr(idx, prefix))
                    .unwrap_or_else(|| Expr::Const {
                        width: 32,
                        signed: false,
                        bits: "0".repeat(32),
                        mask_z: None,
                        mask_xz: None,
                        fill_bit: None,
                    });
                if let Expr::Ref { name, .. } = &base_expr {
                    if let Some(mm) = self
                        .lookup_local_array(name)
                        .or_else(|| self.mem_meta.get(name))
                    {
                        return Expr::MemSelect {
                            width: mm.data_width,
                            signed: mm.signed,
                            value: Box::new(base_expr),
                            selector: Box::new(selector),
                        };
                    }
                }
                let (rl, rr) = if let Expr::Ref { name, .. } = &base_expr {
                    self.sig_meta
                        .get(name)
                        .map(|m| (m.range_left, m.range_right))
                        .unwrap_or((None, None))
                } else {
                    (None, None)
                };
                Expr::BitSelect {
                    width: n.get_int_field("VpiSize").unwrap_or(1).max(1) as u32,
                    signed: false,
                    value: Box::new(base_expr),
                    selector: Box::new(selector),
                    range_left: rl,
                    range_right: rr,
                }
            }
            UhdmObjectType::PartSelect => {
                let raw_name = n.get_string_field("VpiName").unwrap_or("");
                let base_expr = self.lower_select_base(id, raw_name, prefix);
                let l_id = n.get_ref_field("Left_range");
                let r_id = n.get_ref_field("Right_range");
                let left_const = l_id.and_then(|e| self.eval_const_i64_in_scope(e, prefix));
                let right_const = r_id.and_then(|e| self.eval_const_i64_in_scope(e, prefix));
                let w = match (left_const, right_const) {
                    (Some(l), Some(r)) => ((l - r).unsigned_abs() as u32) + 1,
                    _ => n.get_int_field("VpiSize").unwrap_or(1).max(1) as u32,
                };
                let (rl, rr) = if let Expr::Ref { name, .. } = &base_expr {
                    self.sig_meta
                        .get(name)
                        .map(|m| (m.range_left, m.range_right))
                        .unwrap_or((None, None))
                } else {
                    (None, None)
                };
                Expr::RangeSelect {
                    width: w,
                    signed: false,
                    value: Box::new(base_expr),
                    sel_kind: "simple".to_string(),
                    left_const,
                    right_const,
                    left: l_id.map(|e| Box::new(self.lower_expr(e, prefix))),
                    right: r_id.map(|e| Box::new(self.lower_expr(e, prefix))),
                    range_left: rl,
                    range_right: rr,
                }
            }
            UhdmObjectType::IndexedPartSelect => {
                let raw_name = n.get_string_field("VpiName").unwrap_or("");
                let base_expr = self.lower_select_base(id, raw_name, prefix);
                let b_id = n.get_ref_field("Base_expr");
                let w_id = n.get_ref_field("Width_expr");
                let left_const = b_id.and_then(|e| self.eval_const_i64_in_scope(e, prefix));
                let right_const = w_id.and_then(|e| self.eval_const_i64_in_scope(e, prefix));
                let w = right_const
                    .map(|v| v.max(1) as u32)
                    .unwrap_or_else(|| n.get_int_field("VpiSize").unwrap_or(1).max(1) as u32);
                let sel_kind = match n
                    .get_int_field("VpiIndexedPartSelectType")
                    .unwrap_or(VPI_POS_INDEXED as i64) as i32
                {
                    VPI_NEG_INDEXED => "indexed_down",
                    _ => "indexed_up",
                };
                let (rl, rr) = if let Expr::Ref { name, .. } = &base_expr {
                    self.sig_meta
                        .get(name)
                        .map(|m| (m.range_left, m.range_right))
                        .unwrap_or((None, None))
                } else {
                    (None, None)
                };
                Expr::RangeSelect {
                    width: w,
                    signed: false,
                    value: Box::new(base_expr),
                    sel_kind: sel_kind.to_string(),
                    left_const,
                    right_const,
                    left: b_id.map(|e| Box::new(self.lower_expr(e, prefix))),
                    right: w_id.map(|e| Box::new(self.lower_expr(e, prefix))),
                    range_left: rl,
                    range_right: rr,
                }
            }
            UhdmObjectType::Operation => self.lower_operation(id, prefix),
            UhdmObjectType::SysFuncCall => {
                let name = n.get_string_field("VpiName").unwrap_or("$unknown").to_string();
                let args: Vec<Expr> = n
                    .get_list_field("Tf_call_args")
                    .iter()
                    .map(|&a| self.lower_expr(a, prefix))
                    .collect();
                if (name == "$signed" || name == "$unsigned") && !args.is_empty() {
                    let arg = args.into_iter().next().unwrap();
                    return Expr::Conv {
                        width: arg.width(),
                        signed: name == "$signed",
                        operand: Box::new(arg),
                    };
                }
                let width = match name.as_str() {
                    "$past" => args.first().map(|a| a.width()).unwrap_or(1),
                    "$rose" | "$fell" | "$stable" | "$changed" | "$initstate" | "$onehot"
                    | "$onehot0" | "$isunknown" => 1,
                    "$clog2" | "$bits" | "$countones" | "$countbits" => 32,
                    _ => n.get_int_field("VpiSize").unwrap_or(1).max(1) as u32,
                };
                let call_signed = if name == "$past" {
                    args.first().map(|a| a.is_signed()).unwrap_or(false)
                } else {
                    false
                };
                Expr::Call {
                    name,
                    width,
                    signed: call_signed,
                    args,
                }
            }
            UhdmObjectType::FuncCall => {
                let name = n.get_string_field("VpiName").unwrap_or("fn").to_string();
                let args: Vec<Expr> = n
                    .get_list_field("Tf_call_args")
                    .iter()
                    .map(|&a| self.lower_expr(a, prefix))
                    .collect();
                let mut fmeta = self.funcs.get(&format!("{prefix}{name}")).cloned();
                if fmeta.is_none() {
                    let mut cur = prefix.trim_end_matches('.');
                    while !cur.is_empty() {
                        if let Some(dot) = cur.rfind('.') {
                            cur = &cur[..dot];
                            if let Some(m) = self.funcs.get(&format!("{cur}.{name}")) {
                                fmeta = Some(m.clone());
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
                if fmeta.is_none() {
                    fmeta = self.funcs.get(&name).cloned();
                }
                if let Some(fm) = fmeta {
                    let saved_len = self.local_scope_vars.len();
                    self.local_scope_vars.push(name.clone());
                    for p in &fm.params {
                        self.local_scope_vars.push(p.clone());
                    }
                    for (vname, _, _, _) in &fm.locals {
                        self.local_scope_vars.push(vname.clone());
                    }
                    let body_stmt = fm
                        .body
                        .map(|b| self.lower_stmt(b, &fm.scope_prefix))
                        .unwrap_or(Stmt::Empty);
                    let body = if fm.locals.is_empty() {
                        body_stmt
                    } else {
                        let mut stmts = Vec::with_capacity(fm.locals.len() + 1);
                        for (vname, vw, vs, vinit) in fm.locals {
                            let init_expr = vinit.map(|e| self.lower_expr(e, &fm.scope_prefix));
                            stmts.push(Stmt::VarDecl {
                                name: vname,
                                width: vw,
                                signed: vs,
                                init: init_expr,
                            });
                        }
                        stmts.push(body_stmt);
                        Stmt::Block {
                            label: None,
                            items: stmts,
                        }
                    };
                    self.local_scope_vars.truncate(saved_len);
                    Expr::FuncCall {
                        name,
                        width: fm.width,
                        signed: fm.signed,
                        params: fm.params,
                        args,
                        body: Box::new(body),
                    }
                } else {
                    Expr::Call {
                        name,
                        width: n.get_int_field("VpiSize").unwrap_or(32).max(1) as u32,
                        signed: n.get_bool_field("VpiSigned"),
                        args,
                    }
                }
            }
            other => {
                if std::env::var_os("VF_DEBUG_UNSUPPORTED").is_some() {
                    eprintln!("[vfe_frontend] Expr::Unsupported node {:?} name={:?} prefix={}", other, n.get_string_field("VpiName"), prefix);
                }
                Expr::Unsupported {
                    width: n.get_int_field("VpiSize").unwrap_or(1).max(1) as u32,
                    signed: false,
                }
            }
        }
    }

    fn try_resolve_nonlocal_param_expr(&self, raw_name: &str, prefix: &str) -> Option<Expr> {
        let local_cand = format!("{prefix}{raw_name}");
        let is_local_var = self.local_scope_vars.iter().any(|v| v == raw_name);
        let is_local_sig = self.sig_meta.contains_key(&local_cand)
            || self.mem_meta.contains_key(&local_cand);
        if !is_local_var && !is_local_sig {
            if let Some((w, s, bits)) = self.resolve_param(raw_name, prefix) {
                return Some(Expr::Const {
                    width: w.max(1),
                    signed: s,
                    bits,
                    mask_z: None,
                    mask_xz: None,
                    fill_bit: None,
                });
            }
        }
        None
    }

    fn lower_select_base(&mut self, id: UhdmNodeId, raw_name: &str, prefix: &str) -> Expr {
        let n = self.db.node(id);
        if let Some(ag) = n.get_ref_field("Actual_group") {
            let agn = self.db.node(ag);
            if is_decl_object_type(agn.object_type()) {
                let bname = agn.get_string_field("VpiName").unwrap_or(raw_name);
                let resolved = self.resolve_signal_name(bname, prefix);
                if let Some(meta) = self.sig_meta.get(&resolved) {
                    return Expr::Ref {
                        name: resolved,
                        width: meta.width,
                        signed: meta.signed,
                    };
                }
                let (w, s, _, _) = self.decl_width_signed_range(ag);
                return Expr::Ref {
                    name: resolved,
                    width: w.max(1),
                    signed: s,
                };
            }
            return self.lower_expr(ag, prefix);
        }
        if let Some(c_expr) = self.try_resolve_nonlocal_param_expr(raw_name, prefix) {
            return c_expr;
        }
        let resolved = self.resolve_signal_name(raw_name, prefix);
        let meta = self.sig_meta.get(&resolved).cloned().unwrap_or(SigMeta {
            width: 32,
            signed: false,
            range_left: None,
            range_right: None,
        });
        Expr::Ref {
            name: resolved,
            width: meta.width,
            signed: meta.signed,
        }
    }

    fn eval_const_i64_in_scope(&self, id: UhdmNodeId, prefix: &str) -> Option<i64> {
        let n = self.db.node(id);
        match n.object_type() {
            UhdmObjectType::Constant => {
                let v = n.get_string_field("VpiValue")?;
                parse_vpi_value_i64(v)
            }
            UhdmObjectType::Parameter | UhdmObjectType::RefObj => {
                if let Some(raw) = n.get_string_field("VpiName") {
                    if let Some((w, is_signed, bits)) = self.resolve_param(raw, prefix) {
                        if let Ok(u) = u64::from_str_radix(&bits, 2) {
                            if is_signed && w > 0 && w < 64 && ((u >> (w - 1)) & 1) != 0 {
                                let sign_ext = u | (!0u64 << w);
                                return Some(sign_ext as i64);
                            }
                            return Some(u as i64);
                        }
                    }
                }
                if let Some(v) = n.get_string_field("VpiValue") {
                    if let Some(parsed) = parse_vpi_value_i64(v) {
                        return Some(parsed);
                    }
                }
                if let Some(ag) = n.get_ref_field("Actual_group") {
                    if ag != id {
                        if let Some(val) = self.eval_const_i64_in_scope(ag, prefix) {
                            return Some(val);
                        }
                    }
                }
                if let Some(ex) = n.get_ref_field("Expr") {
                    if ex != id {
                        return self.eval_const_i64_in_scope(ex, prefix);
                    }
                }
                None
            }
            UhdmObjectType::Operation => {
                let op = n.get_int_field("VpiOpType").unwrap_or(0) as i32;
                let ops = n.get_list_field("Operands");
                if ops.len() == 1 {
                    let a = self.eval_const_i64_in_scope(ops[0], prefix)?;
                    match op {
                        VPI_MINUS_OP => Some(a.wrapping_neg()),
                        VPI_PLUS_OP => Some(a),
                        VPI_BIT_NEG_OP => Some(!a),
                        VPI_NOT_OP => Some(i64::from(a == 0)),
                        _ => None,
                    }
                } else if ops.len() == 2 {
                    let a = self.eval_const_i64_in_scope(ops[0], prefix)?;
                    let b = self.eval_const_i64_in_scope(ops[1], prefix)?;
                    match op {
                        VPI_ADD_OP => Some(a.wrapping_add(b)),
                        VPI_SUB_OP => Some(a.wrapping_sub(b)),
                        VPI_MULT_OP => Some(a.wrapping_mul(b)),
                        VPI_DIV_OP if b != 0 => Some(a / b),
                        VPI_MOD_OP if b != 0 => Some(a % b),
                        VPI_L_SHIFT_OP => Some(a.wrapping_shl(b as u32)),
                        VPI_R_SHIFT_OP => Some(((a as u64).wrapping_shr(b as u32)) as i64),
                        VPI_BIT_AND_OP => Some(a & b),
                        VPI_BIT_OR_OP => Some(a | b),
                        VPI_BIT_XOR_OP => Some(a ^ b),
                        _ => None,
                    }
                } else {
                    None
                }
            }
            UhdmObjectType::PartSelect => {
                let base_id = n.get_ref_field("Actual_group")?;
                let base = self.eval_const_i64_in_scope(base_id, prefix)? as u64;
                let l = self.eval_const_i64_in_scope(n.get_ref_field("Left_range")?, prefix)?;
                let r = self.eval_const_i64_in_scope(n.get_ref_field("Right_range")?, prefix)?;
                let lo = l.min(r) as u32;
                let w = ((l - r).unsigned_abs() as u32) + 1;
                if lo >= 64 || w == 0 {
                    return Some(0);
                }
                let shifted = base >> lo;
                let mask = if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
                Some((shifted & mask) as i64)
            }
            UhdmObjectType::IndexedPartSelect => {
                let base_id = n.get_ref_field("Actual_group")?;
                let base = self.eval_const_i64_in_scope(base_id, prefix)? as u64;
                let b = self.eval_const_i64_in_scope(n.get_ref_field("Base_expr")?, prefix)?;
                let w = self.eval_const_i64_in_scope(n.get_ref_field("Width_expr")?, prefix)?;
                if w <= 0 {
                    return Some(0);
                }
                let ty = n
                    .get_int_field("VpiIndexedPartSelectType")
                    .unwrap_or(VPI_POS_INDEXED as i64) as i32;
                let lo = if ty == VPI_NEG_INDEXED { b - w + 1 } else { b };
                if lo < 0 || lo >= 64 {
                    return Some(0);
                }
                let w = w as u32;
                let shifted = base >> (lo as u32);
                let mask = if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
                Some((shifted & mask) as i64)
            }
            _ => self.eval_const_i64(id),
        }
    }

    fn lower_operation(&mut self, id: UhdmNodeId, prefix: &str) -> Expr {
        let n = self.db.node(id);
        let op = n.get_int_field("VpiOpType").unwrap_or(0) as i32;
        let op_ids = n.get_list_field("Operands");
        let signed = n.get_bool_field("VpiSigned");

        match op {
            VPI_CONCAT_OP => {
                let operands: Vec<Expr> = op_ids.iter().map(|&o| self.lower_expr(o, prefix)).collect();
                let width: u32 = operands.iter().map(|e| e.width()).sum::<u32>().max(1);
                Expr::Concat {
                    width,
                    signed: false,
                    operands,
                }
            }
            VPI_MULTI_CONCAT_OP if op_ids.len() >= 2 => {
                let count = self.eval_const_i64_in_scope(op_ids[0], prefix).unwrap_or(1).max(0) as u64;
                let inner_ops: Vec<Expr> = op_ids[1..]
                    .iter()
                    .map(|&o| self.lower_expr(o, prefix))
                    .collect();
                let inner_w: u32 = inner_ops.iter().map(|e| e.width()).sum::<u32>().max(1);
                let concat = if inner_ops.len() == 1 {
                    inner_ops.into_iter().next().unwrap()
                } else {
                    Expr::Concat {
                        width: inner_w,
                        signed: false,
                        operands: inner_ops,
                    }
                };
                Expr::Replicate {
                    width: (inner_w as u64 * count) as u32,
                    signed: false,
                    count,
                    concat: Box::new(concat),
                }
            }
            VPI_CONDITION_OP if op_ids.len() == 3 => {
                // Short-circuit constant conditions (e.g., `ID_ENABLE ? m_axis[16:9] : 8'd0`
                // where the disabled branch has an out-of-range slice).
                if let Some(cv) = self.eval_const_i64_in_scope(op_ids[0], prefix) {
                    return if cv != 0 {
                        self.lower_expr(op_ids[1], prefix)
                    } else {
                        self.lower_expr(op_ids[2], prefix)
                    };
                }
                let cond = self.lower_expr(op_ids[0], prefix);
                let mut then = self.lower_expr(op_ids[1], prefix);
                let mut else_expr = self.lower_expr(op_ids[2], prefix);
                let width = then.width().max(else_expr.width());
                propagate_context_width(&mut then, width);
                propagate_context_width(&mut else_expr, width);
                let s = then.is_signed() && else_expr.is_signed();
                Expr::Ternary {
                    width,
                    signed: s,
                    cond: Box::new(cond),
                    then: Box::new(then),
                    else_expr: Box::new(else_expr),
                }
            }
            VPI_CAST_OP if !op_ids.is_empty() => {
                let mut inner = self.lower_expr(op_ids[0], prefix);
                let raw_sz = n.get_int_field("VpiSize");
                let target_w = match raw_sz {
                    Some(sz) if sz > 0 => sz as u32,
                    _ => inner.width().max(1),
                };
                propagate_context_width(&mut inner, target_w);
                let target_signed = if let Some(ts) = n.get_ref_field("Typespec") {
                    self.typespec_width_signed_range(ts).1
                } else {
                    inner.is_signed()
                };
                Expr::Conv {
                    width: target_w,
                    signed: target_signed,
                    operand: Box::new(inner),
                }
            }
            VPI_ASSIGNMENT_PATTERN_OP => {
                if op_ids.is_empty() {
                    let w = n.get_int_field("VpiSize").unwrap_or(1).max(1) as u32;
                    Expr::Const {
                        width: w,
                        signed: false,
                        bits: "0".repeat(w as usize),
                        mask_z: None,
                        mask_xz: None,
                        fill_bit: None,
                    }
                } else if op_ids.len() == 1 {
                    self.lower_expr(op_ids[0], prefix)
                } else {
                    let operands: Vec<Expr> = op_ids.iter().map(|&o| self.lower_expr(o, prefix)).collect();
                    let width: u32 = operands.iter().map(|e| e.width()).sum::<u32>().max(1);
                    Expr::Concat {
                        width,
                        signed: false,
                        operands,
                    }
                }
            }
            VPI_INSIDE_OP if op_ids.len() >= 2 => {
                let left = self.lower_expr(op_ids[0], prefix);
                let ranges = op_ids[1..]
                    .iter()
                    .map(|&o| self.lower_expr(o, prefix))
                    .collect();
                Expr::Inside {
                    width: 1,
                    signed: false,
                    left: Box::new(left),
                    ranges,
                }
            }
            _ if op_ids.len() == 1 => {
                let operand = self.lower_expr(op_ids[0], prefix);
                let (op_name, width) = match op {
                    VPI_PLUS_OP => ("Plus", operand.width()),
                    VPI_MINUS_OP => ("Minus", operand.width()),
                    VPI_BIT_NEG_OP => ("BitwiseNot", operand.width()),
                    VPI_NOT_OP => ("LogicalNot", 1),
                    VPI_UNARY_AND_OP => ("BitwiseAnd", 1),
                    VPI_UNARY_NAND_OP => ("BitwiseNand", 1),
                    VPI_UNARY_OR_OP => ("BitwiseOr", 1),
                    VPI_UNARY_NOR_OP => ("BitwiseNor", 1),
                    VPI_UNARY_XOR_OP => ("BitwiseXor", 1),
                    VPI_UNARY_X_NOR_OP => ("BitwiseXnor", 1),
                    VPI_POST_INC_OP => ("Postincrement", operand.width()),
                    VPI_PRE_INC_OP => ("Preincrement", operand.width()),
                    VPI_POST_DEC_OP => ("Postdecrement", operand.width()),
                    VPI_PRE_DEC_OP => ("Predecrement", operand.width()),
                    _ => ("Plus", operand.width()),
                };
                Expr::Unary {
                    op: op_name.to_string(),
                    width,
                    signed: if width == 1 { false } else { operand.is_signed() || signed },
                    operand: Box::new(operand),
                }
            }
            _ if op_ids.len() == 2 => {
                if matches!(op, VPI_EQ_OP | VPI_NEQ_OP) {
                    if let (Some(ls), Some(rs)) = (
                        self.resolve_string_expr(op_ids[0], prefix),
                        self.resolve_string_expr(op_ids[1], prefix),
                    ) {
                        let eq = ls == rs;
                        let bit = if (op == VPI_EQ_OP) == eq { "1" } else { "0" };
                        return Expr::Const {
                            width: 1,
                            signed: false,
                            bits: bit.to_string(),
                            mask_z: None,
                            mask_xz: None,
                            fill_bit: None,
                        };
                    }
                }
                let mut left = self.lower_expr(op_ids[0], prefix);
                let mut right = self.lower_expr(op_ids[1], prefix);
                let max_w = left.width().max(right.width());
                let both_signed = (left.is_signed() && right.is_signed()) || signed;
                let (op_name, width, res_signed, prop_operands) = match op {
                    VPI_ADD_OP => ("Add", max_w, both_signed, true),
                    VPI_SUB_OP => ("Subtract", max_w, both_signed, true),
                    VPI_MULT_OP => ("Multiply", max_w, both_signed, true),
                    VPI_DIV_OP => ("Divide", max_w, both_signed, true),
                    VPI_MOD_OP => ("Mod", max_w, both_signed, true),
                    VPI_POWER_OP => ("Power", left.width(), left.is_signed(), false),
                    VPI_BIT_AND_OP => ("BinaryAnd", max_w, both_signed, true),
                    VPI_BIT_OR_OP => ("BinaryOr", max_w, both_signed, true),
                    VPI_BIT_XOR_OP => ("BinaryXor", max_w, both_signed, true),
                    VPI_BIT_X_NOR_OP => ("BinaryXnor", max_w, both_signed, true),
                    VPI_L_SHIFT_OP => ("LogicalShiftLeft", left.width(), left.is_signed(), false),
                    VPI_R_SHIFT_OP => ("LogicalShiftRight", left.width(), false, false),
                    VPI_ARITH_L_SHIFT_OP => ("ArithmeticShiftLeft", left.width(), left.is_signed(), false),
                    VPI_ARITH_R_SHIFT_OP => ("ArithmeticShiftRight", left.width(), left.is_signed(), false),
                    VPI_LOG_AND_OP => ("LogicalAnd", 1, false, false),
                    VPI_LOG_OR_OP => ("LogicalOr", 1, false, false),
                    VPI_IMPLY_OP => ("LogicalImplication", 1, false, false),
                    VPI_IFF_OP => ("LogicalEquivalence", 1, false, false),
                    VPI_EQ_OP => ("Equality", 1, false, true),
                    VPI_NEQ_OP => ("Inequality", 1, false, true),
                    VPI_CASE_EQ_OP => ("CaseEquality", 1, false, true),
                    VPI_CASE_NEQ_OP => ("CaseInequality", 1, false, true),
                    VPI_WILD_EQ_OP => ("WildcardEquality", 1, false, true),
                    VPI_WILD_NEQ_OP => ("WildcardInequality", 1, false, true),
                    VPI_LT_OP => ("LessThan", 1, false, true),
                    VPI_LE_OP => ("LessThanEqual", 1, false, true),
                    VPI_GT_OP => ("GreaterThan", 1, false, true),
                    VPI_GE_OP => ("GreaterThanEqual", 1, false, true),
                    _ => ("BinaryOr", max_w, false, true),
                };
                if prop_operands {
                    propagate_context_width(&mut left, max_w);
                    propagate_context_width(&mut right, max_w);
                }
                Expr::Binary {
                    op: op_name.to_string(),
                    width,
                    signed: res_signed,
                    left: Box::new(left),
                    right: Box::new(right),
                }
            }
            _ => {
                if std::env::var_os("VF_DEBUG_UNSUPPORTED").is_some() {
                    eprintln!("[vfe_frontend] Expr::Unsupported op={} n_ops={} prefix={}", op, op_ids.len(), prefix);
                }
                Expr::Unsupported {
                    width: n.get_int_field("VpiSize").unwrap_or(1).max(1) as u32,
                    signed: false,
                }
            }
        }
    }
}

fn is_decl_object_type(ot: UhdmObjectType) -> bool {
    matches!(
        ot,
        UhdmObjectType::LogicNet
            | UhdmObjectType::LogicVar
            | UhdmObjectType::IntegerVar
            | UhdmObjectType::IntVar
            | UhdmObjectType::BitVar
            | UhdmObjectType::ByteVar
            | UhdmObjectType::ShortIntVar
            | UhdmObjectType::LongIntVar
            | UhdmObjectType::TimeVar
            | UhdmObjectType::EnumVar
            | UhdmObjectType::StructVar
            | UhdmObjectType::UnionVar
            | UhdmObjectType::ArrayVar
            | UhdmObjectType::IoDecl
    )
}

/// IEEE 1800-2017 Table 11-21 context-determined width propagation.
/// Widens context-determined arithmetic/bitwise/ternary/unary expressions to
/// `target_width` (when `target_width > expr.width()`) so carry bits and
/// wide-context operations match IEEE 1800 / C++ Slang semantics.
fn propagate_context_width(expr: &mut Expr, target_width: u32) {
    if target_width <= expr.width() {
        return;
    }
    match expr {
        Expr::Const {
            width,
            bits,
            mask_z,
            mask_xz,
            fill_bit: Some(ch),
            ..
        } => {
            *width = target_width;
            let n = target_width as usize;
            match *ch {
                '1' => {
                    *bits = "1".repeat(n);
                    *mask_z = None;
                    *mask_xz = None;
                }
                'z' | 'Z' | '?' => {
                    *bits = "0".repeat(n);
                    *mask_z = Some("0".repeat(n));
                    *mask_xz = Some("0".repeat(n));
                }
                'x' | 'X' => {
                    *bits = "0".repeat(n);
                    *mask_z = Some("1".repeat(n));
                    *mask_xz = Some("0".repeat(n));
                }
                _ => {
                    *bits = "0".repeat(n);
                    *mask_z = None;
                    *mask_xz = None;
                }
            }
        }
        Expr::Binary {
            op,
            width,
            left,
            right,
            ..
        } => {
            if matches!(
                op.as_str(),
                "Add"
                    | "Subtract"
                    | "Multiply"
                    | "Divide"
                    | "Mod"
                    | "BinaryAnd"
                    | "BinaryOr"
                    | "BinaryXor"
                    | "BinaryXnor"
            ) {
                *width = target_width;
                propagate_context_width(left, target_width);
                propagate_context_width(right, target_width);
            } else if matches!(
                op.as_str(),
                "Power"
                    | "LogicalShiftLeft"
                    | "LogicalShiftRight"
                    | "ArithmeticShiftLeft"
                    | "ArithmeticShiftRight"
            ) {
                *width = target_width;
                propagate_context_width(left, target_width);
            }
        }
        Expr::Unary {
            op,
            width,
            operand,
            ..
        } => {
            if matches!(op.as_str(), "Plus" | "Minus" | "BitwiseNot") {
                *width = target_width;
                propagate_context_width(operand, target_width);
            }
        }
        Expr::Ternary {
            width,
            then,
            else_expr,
            ..
        } => {
            *width = target_width;
            propagate_context_width(then, target_width);
            propagate_context_width(else_expr, target_width);
        }
        _ => {}
    }
}

fn parse_vpi_value_i64(v: &str) -> Option<i64> {
    let (tag, body) = v.split_once(':').unwrap_or(("INT", v));
    let body = body.trim().replace('_', "");
    match tag {
        "INT" | "DEC" => body.parse::<i64>().ok(),
        "UINT" => body.parse::<u64>().ok().map(|u| u as i64),
        "HEX" => i64::from_str_radix(&body, 16).ok(),
        "BIN" => i64::from_str_radix(&body, 2).ok(),
        "OCT" => i64::from_str_radix(&body, 8).ok(),
        _ => body.parse::<i64>().ok(),
    }
}

fn parse_vpi_value_bits(v: &str, size_hint: u32, signed: bool) -> (u32, bool, String) {
    let (w, s, bits, _, _) = parse_vpi_value_bits_masked(v, size_hint, signed);
    (w, s, bits)
}

fn pad_or_trim_bits(raw: String, w: u32, pad_ch: char) -> String {
    let len = raw.len() as u32;
    if len < w {
        format!("{}{raw}", pad_ch.to_string().repeat((w - len) as usize))
    } else if len > w {
        raw[(len - w) as usize..].to_string()
    } else {
        raw
    }
}

fn parse_vpi_value_bits_masked(
    v: &str,
    size_hint: u32,
    signed: bool,
) -> (u32, bool, String, Option<String>, Option<String>) {
    let (tag, body) = v.split_once(':').unwrap_or(("INT", v));
    let body = body.trim().replace('_', "");
    let w = size_hint.max(1);
    match tag {
        "SCAL" => {
            let ch = body.chars().next().unwrap_or('0');
            let n = w as usize;
            match ch {
                '1' => (w, signed, "1".repeat(n), None, None),
                'z' | 'Z' | '?' => (w, signed, "0".repeat(n), Some("0".repeat(n)), Some("0".repeat(n))),
                'x' | 'X' => (w, signed, "0".repeat(n), Some("1".repeat(n)), Some("0".repeat(n))),
                _ => (w, signed, "0".repeat(n), None, None),
            }
        }
        "OCT" => {
            let mut bits = String::with_capacity(body.len() * 3);
            let mut mz = String::with_capacity(body.len() * 3);
            let mut mxz = String::with_capacity(body.len() * 3);
            let mut has_z = false;
            let mut has_xz = false;
            for ch in body.chars() {
                if matches!(ch, 'z' | 'Z' | '?') {
                    bits.push_str("000");
                    mz.push_str("000");
                    mxz.push_str("000");
                    has_z = true;
                    has_xz = true;
                } else if matches!(ch, 'x' | 'X') {
                    bits.push_str("000");
                    mz.push_str("111");
                    mxz.push_str("000");
                    has_xz = true;
                } else {
                    let digit = ch.to_digit(8).unwrap_or(0);
                    for b in (0..3).rev() {
                        bits.push(if ((digit >> b) & 1) != 0 { '1' } else { '0' });
                    }
                    mz.push_str("111");
                    mxz.push_str("111");
                }
            }
            let msb_z = body.chars().next().is_some_and(|c| matches!(c, 'z' | 'Z' | '?'));
            let msb_x = body.chars().next().is_some_and(|c| matches!(c, 'x' | 'X'));
            let padded_bits = pad_or_trim_bits(bits, w, '0');
            let mask_z = if has_z {
                Some(pad_or_trim_bits(mz, w, if msb_z { '0' } else { '1' }))
            } else {
                None
            };
            let mask_xz = if has_xz {
                Some(pad_or_trim_bits(mxz, w, if msb_z || msb_x { '0' } else { '1' }))
            } else {
                None
            };
            (w, signed, padded_bits, mask_z, mask_xz)
        }
        "BIN" => {
            let mut bits = String::with_capacity(body.len());
            let mut mz = String::with_capacity(body.len());
            let mut mxz = String::with_capacity(body.len());
            let mut has_z = false;
            let mut has_xz = false;
            for ch in body.chars() {
                match ch {
                    '1' => {
                        bits.push('1');
                        mz.push('1');
                        mxz.push('1');
                    }
                    '0' => {
                        bits.push('0');
                        mz.push('1');
                        mxz.push('1');
                    }
                    'z' | 'Z' | '?' => {
                        bits.push('0');
                        mz.push('0');
                        mxz.push('0');
                        has_z = true;
                        has_xz = true;
                    }
                    'x' | 'X' => {
                        bits.push('0');
                        mz.push('1');
                        mxz.push('0');
                        has_xz = true;
                    }
                    _ => {
                        bits.push('0');
                        mz.push('1');
                        mxz.push('1');
                    }
                }
            }
            let msb_z = body.chars().next().is_some_and(|c| matches!(c, 'z' | 'Z' | '?'));
            let msb_x = body.chars().next().is_some_and(|c| matches!(c, 'x' | 'X'));
            let padded_bits = pad_or_trim_bits(bits, w, '0');
            let mask_z = if has_z {
                Some(pad_or_trim_bits(mz, w, if msb_z { '0' } else { '1' }))
            } else {
                None
            };
            let mask_xz = if has_xz {
                Some(pad_or_trim_bits(mxz, w, if msb_z || msb_x { '0' } else { '1' }))
            } else {
                None
            };
            (w, signed, padded_bits, mask_z, mask_xz)
        }
        "HEX" => {
            let mut bits = String::with_capacity(body.len() * 4);
            let mut mz = String::with_capacity(body.len() * 4);
            let mut mxz = String::with_capacity(body.len() * 4);
            let mut has_z = false;
            let mut has_xz = false;
            for ch in body.chars() {
                if matches!(ch, 'z' | 'Z' | '?') {
                    bits.push_str("0000");
                    mz.push_str("0000");
                    mxz.push_str("0000");
                    has_z = true;
                    has_xz = true;
                } else if matches!(ch, 'x' | 'X') {
                    bits.push_str("0000");
                    mz.push_str("1111");
                    mxz.push_str("0000");
                    has_xz = true;
                } else {
                    let nibble = ch.to_digit(16).unwrap_or(0);
                    for b in (0..4).rev() {
                        bits.push(if ((nibble >> b) & 1) != 0 { '1' } else { '0' });
                    }
                    mz.push_str("1111");
                    mxz.push_str("1111");
                }
            }
            let msb_z = body.chars().next().is_some_and(|c| matches!(c, 'z' | 'Z' | '?'));
            let msb_x = body.chars().next().is_some_and(|c| matches!(c, 'x' | 'X'));
            let padded_bits = pad_or_trim_bits(bits, w, '0');
            let mask_z = if has_z {
                Some(pad_or_trim_bits(mz, w, if msb_z { '0' } else { '1' }))
            } else {
                None
            };
            let mask_xz = if has_xz {
                Some(pad_or_trim_bits(mxz, w, if msb_z || msb_x { '0' } else { '1' }))
            } else {
                None
            };
            (w, signed, padded_bits, mask_z, mask_xz)
        }
        "UINT" => {
            let u = body.parse::<u128>().unwrap_or(0);
            let s = format!("{u:0width$b}", width = w as usize);
            (w, signed, pad_or_trim_bits(s, w, '0'), None, None)
        }
        _ => {
            // INT / DEC (may be negative)
            if let Ok(iv) = body.parse::<i128>() {
                let mut s = String::with_capacity(w as usize);
                let sign_bit = if iv < 0 { '1' } else { '0' };
                let u = iv as u128;
                for i in (0..w).rev() {
                    if i < 128 {
                        s.push(if ((u >> i) & 1) != 0 { '1' } else { '0' });
                    } else {
                        s.push(sign_bit);
                    }
                }
                return (w, signed, s, None, None);
            }
            (w, signed, "0".repeat(w as usize), None, None)
        }
    }
}
