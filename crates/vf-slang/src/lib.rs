pub mod ast;
pub mod lower;
pub mod vfe_frontend;

use anyhow::{anyhow, bail, Result};
#[cfg(feature = "cpp-slang")]
use std::ffi::{CStr, CString};
#[cfg(feature = "cpp-slang")]
use std::os::raw::c_char;
use std::path::PathBuf;
use vf_ir::Module;

#[cfg(feature = "cpp-slang")]
extern "C" {
    fn vf_slang_elaborate(
        argc: i32,
        argv: *const *const c_char,
        out_json: *mut *mut c_char,
        out_diag: *mut *mut c_char,
    ) -> i32;
    fn vf_slang_free_string(ptr: *mut c_char);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Frontend {
    /// Respect `VF_FRONTEND` env var (`vfe`/`vfe-rs`/`rust`, `vfe-cpp`/`cpp`, `vfe-cs`/`csharp`, `slang`), defaulting to pure-Rust `vfe-rs`.
    #[default]
    Auto,
    /// Embedded upstream C++ Slang frontend (via JSON bridge; requires `--features cpp-slang`).
    Slang,
    /// Pure-Rust `velosim-frontend/rust` (`vfe-rs`) UHDM frontend (zero C++, zero JSON).
    VfeRs,
    /// C++26 `velosim-frontend/cpp` (`vfe-cpp`) UHDM frontend (packed Cap'n Proto UHDM).
    VfeCpp,
    /// C# .NET 11 `velosim-frontend/csharp` (`vfe-cs`) UHDM frontend (packed Cap'n Proto UHDM).
    VfeCsharp,
}

#[derive(Debug, Clone, Default)]
pub struct CompileOptions {
    pub files: Vec<PathBuf>,
    pub top: Option<String>,
    pub defines: Vec<String>,
    pub include_dirs: Vec<PathBuf>,
    pub params: Vec<String>,
    /// Define `FORMAL` preprocessor macro automatically (default: true).
    pub formal_mode: bool,
    /// Select SystemVerilog elaboration frontend (`Auto`, `VfeRs`, `VfeCpp`, `VfeCsharp`, or `Slang`).
    pub frontend: Frontend,
}

impl CompileOptions {
    pub fn for_files(files: Vec<PathBuf>) -> Self {
        Self {
            files,
            formal_mode: true,
            ..Default::default()
        }
    }

    pub fn effective_frontend(&self) -> Frontend {
        match self.frontend {
            Frontend::Auto => match std::env::var("VF_FRONTEND").ok().as_deref() {
                Some("slang" | "cpp-slang") => Frontend::Slang,
                Some("cpp" | "vfe-cpp" | "velosim-cpp") => Frontend::VfeCpp,
                Some("csharp" | "cs" | "vfe-cs" | "vfe-csharp" | "velosim-cs") => {
                    Frontend::VfeCsharp
                }
                _ => Frontend::VfeRs,
            },
            other => other,
        }
    }
}

#[cfg(not(feature = "cpp-slang"))]
pub fn elaborate_json(_opts: &CompileOptions) -> Result<(String, String)> {
    bail!(
        "upstream C++ Slang frontend (`--frontend slang`) is not enabled in this pure-Rust build; \
         rebuild with `--features cpp-slang` or use `--frontend vfe-rs` (default), `vfe-cpp`, or `vfe-cs`"
    )
}

pub(crate) fn strip_win_verbatim(s: String) -> String {
    s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s)
}

#[cfg(feature = "cpp-slang")]
pub fn elaborate_json(opts: &CompileOptions) -> Result<(String, String)> {
    let mut temp_files: Vec<PathBuf> = Vec::new();
    let mut resolved_files: Vec<PathBuf> = Vec::with_capacity(opts.files.len());
    let mut extra_inc_dirs: Vec<PathBuf> = Vec::new();

    for (idx, f) in opts.files.iter().enumerate() {
        if let Ok(src) = std::fs::read_to_string(f) {
            if src.contains("$global_clock") && !src.contains("global clocking") {
                let rewritten = rewrite_yosys_global_clock(&src, &f.to_string_lossy());
                let pid = std::process::id();
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("sv");
                let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("src");
                let tmp = std::env::temp_dir()
                    .join(format!("vf_gclk_{stem}_{idx}_{pid}_{ts}.{ext}"));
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

    let mut args = Vec::new();
    args.push("veloformal".to_string());
    args.push("--allow-use-before-declare".to_string());
    if resolved_files.len() > 1 {
        args.push("--single-unit".to_string());
    }
    if opts.formal_mode {
        args.push("-DFORMAL".to_string());
    }
    for d in &opts.defines {
        args.push(format!("-D{d}"));
    }
    for inc in opts.include_dirs.iter().chain(extra_inc_dirs.iter()) {
        args.push("-I".to_string());
        args.push(strip_win_verbatim(inc.to_string_lossy().into_owned()));
    }
    for p in &opts.params {
        args.push("-G".to_string());
        args.push(p.clone());
    }
    if let Some(top) = &opts.top {
        args.push("--top".to_string());
        args.push(top.clone());
    }
    for f in &resolved_files {
        args.push(strip_win_verbatim(f.to_string_lossy().into_owned()));
    }

    let c_args: Vec<CString> = args
        .iter()
        .map(|s| CString::new(s.as_str()).map_err(|e| anyhow!("invalid argument: {e}")))
        .collect::<Result<_>>()?;
    let ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();

    let mut out_json: *mut c_char = std::ptr::null_mut();
    let mut out_diag: *mut c_char = std::ptr::null_mut();

    let rc = unsafe {
        vf_slang_elaborate(
            ptrs.len() as i32,
            ptrs.as_ptr(),
            &mut out_json,
            &mut out_diag,
        )
    };

    for tmp in temp_files {
        let _ = std::fs::remove_file(tmp);
    }

    let diag = if !out_diag.is_null() {
        let s = unsafe { CStr::from_ptr(out_diag) }
            .to_string_lossy()
            .into_owned();
        unsafe { vf_slang_free_string(out_diag) };
        s
    } else {
        String::new()
    };

    let json = if !out_json.is_null() {
        let s = unsafe { CStr::from_ptr(out_json) }
            .to_string_lossy()
            .into_owned();
        unsafe { vf_slang_free_string(out_json) };
        s
    } else {
        String::new()
    };

    if rc != 0 {
        bail!(
            "slang elaboration failed (code {rc}):\n{}",
            if diag.is_empty() {
                "(no diagnostics)"
            } else {
                &diag
            }
        );
    }

    Ok((json, diag))
}

/// Rewrite Yosys-style `always @($global_clock)` (without an IEEE 1800 `global clocking` block)
/// into `(* gclk *) reg __vf_gbl_clk_N; always @(posedge __vf_gbl_clk_N)` on the same line
/// so Slang elaborates it natively while preserving line numbers.
fn rewrite_yosys_global_clock(src: &str, orig_path: &str) -> String {
    let mut out = String::with_capacity(src.len() + 192);
    let escaped = orig_path.replace('\\', "/").replace('"', "\\\"");
    out.push_str(&format!("`line 1 \"{escaped}\" 0\n"));
    let mut gclk_idx = 0usize;
    for line in src.split_inclusive('\n') {
        if let Some(pos) = line.find("always") {
            let after_always = &line[pos + 6..];
            let trimmed = after_always.trim_start();
            if let Some(after_at) = trimmed.strip_prefix('@') {
                let after_at_ws = after_at.trim_start();
                if let Some(inner) = after_at_ws.strip_prefix('(') {
                    if let Some(close) = inner.find(')') {
                        if inner[..close].trim() == "$global_clock" {
                            let rest = &inner[close + 1..];
                            let indent = &line[..pos];
                            let name = format!("__vf_gbl_clk_{gclk_idx}");
                            gclk_idx += 1;
                            out.push_str(indent);
                            out.push_str(&format!(
                                "(* gclk *) reg {name}; always @(posedge {name}){rest}"
                            ));
                            continue;
                        }
                    }
                }
            }
        }
        out.push_str(line);
    }
    out
}

pub use lower::InstrumentOptions;

pub fn compile_to_ir(opts: &CompileOptions) -> Result<Module> {
    compile_to_ir_with_options(opts, InstrumentOptions::default())
}

pub fn compile_to_ir_with_options(
    opts: &CompileOptions,
    inst: InstrumentOptions,
) -> Result<Module> {
    let design = match opts.effective_frontend() {
        Frontend::VfeRs | Frontend::Auto => vfe_frontend::elaborate_vfe_rs(opts)?,
        Frontend::VfeCpp => vfe_frontend::elaborate_external_uhdm(
            opts,
            vfe_frontend::ExternalUhdmFrontend::Cpp,
        )?,
        Frontend::VfeCsharp => vfe_frontend::elaborate_external_uhdm(
            opts,
            vfe_frontend::ExternalUhdmFrontend::Csharp,
        )?,
        Frontend::Slang => {
            let (json, _diag) = elaborate_json(opts)?;
            serde_json::from_str(&json)
                .map_err(|e| anyhow!("failed to parse slang bridge JSON: {e}"))?
        }
    };
    lower::lower_to_ir_with_options(&design, inst)
}
