use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn run_vf(args: &[&str]) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_veloformal");
    let out = Command::new(bin)
        .current_dir(repo_root())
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
fn cameo_formal_counter_parity_with_vfc() {
    // 1. Prove & cover counter.cameo (migrated from counter.vfc).
    let (code, stdout, stderr) = run_vf(&[
        "contract",
        "examples/18_vfc_contracts/counter.sv",
        "--spec",
        "examples/18_vfc_contracts/counter.cameo",
        "-G",
        "MAX_VAL=5",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "counter.cameo contract failed:\n{stdout}\n{stderr}");
    assert!(stdout.contains("PROVED"), "{stdout}");
    assert!(stdout.contains("REACHED"), "{stdout}");

    // 2. Full 4-Gate Trust Audit on counter.cameo must pass with trustworthy == true.
    let (acode, aout, aerr) = run_vf(&[
        "audit",
        "examples/18_vfc_contracts/counter.sv",
        "--spec",
        "examples/18_vfc_contracts/counter.cameo",
        "-G",
        "MAX_VAL=5",
        "--format",
        "json",
    ]);
    assert_eq!(acode, 0, "counter.cameo audit failed:\n{aout}\n{aerr}");
    let rep: Value = serde_json::from_str(&aout).expect("valid audit JSON");
    assert_eq!(rep["trustworthy"], true, "expected trustworthy=true: {rep}");

    // 3. Portable SVA export from counter.cameo matches counter.vfc output identically!
    let (sc1, sva_vfc, _) = run_vf(&[
        "emit-sva",
        "examples/18_vfc_contracts/counter.vfc",
        "--rtl",
        "examples/18_vfc_contracts/counter.sv",
    ]);
    let (sc2, sva_cameo, _) = run_vf(&[
        "emit-sva",
        "examples/18_vfc_contracts/counter.cameo",
        "--rtl",
        "examples/18_vfc_contracts/counter.sv",
    ]);
    assert_eq!(sc1, 0);
    assert_eq!(sc2, 0);
    assert_eq!(
        sva_vfc, sva_cameo,
        "emit-sva output must be identical between counter.vfc and counter.cameo"
    );
}

#[test]
fn cameo_formal_fifo_and_key_vault_parity_with_vfc() {
    // 1. FIFO contract: identical SVA emission and identical cover reachability between .vfc and .cameo.
    let (sc1, sva_vfc, _) = run_vf(&[
        "emit-sva",
        "examples/18_vfc_contracts/fifo_contract.vfc",
        "--rtl",
        "examples/18_vfc_contracts/fifo_rtl.sv",
    ]);
    let (sc2, sva_cameo, _) = run_vf(&[
        "emit-sva",
        "examples/18_vfc_contracts/fifo_contract.cameo",
        "--rtl",
        "examples/18_vfc_contracts/fifo_rtl.sv",
    ]);
    assert_eq!(sc1, 0);
    assert_eq!(sc2, 0);
    assert_eq!(sva_vfc, sva_cameo, "fifo emit-sva must match .vfc identically");

    let (code, stdout, stderr) = run_vf(&[
        "contract",
        "examples/18_vfc_contracts/fifo_rtl.sv",
        "--spec",
        "examples/18_vfc_contracts/fifo_contract.cameo",
        "--mode",
        "cover",
        "--depth",
        "8",
    ]);
    assert_eq!(code, 0, "fifo_contract.cameo cover failed:\n{stdout}\n{stderr}");
    assert!(stdout.contains("REACHED"), "{stdout}");

    // 2. Key vault security (IFT) + xfree contract parity.
    let (kcode, kout, kerr) = run_vf(&[
        "contract",
        "examples/13_secure_key_vault/key_vault.sv",
        "--spec",
        "examples/18_vfc_contracts/key_vault.cameo",
    ]);
    assert_eq!(kcode, 0, "key_vault.cameo failed:\n{kout}\n{kerr}");
}

#[test]
fn cameo_formal_divider_with_pure_helper_functions() {
    let (code, stdout, stderr) = run_vf(&[
        "contract",
        "examples/18_vfc_contracts/divider.sv",
        "--spec",
        "examples/18_vfc_contracts/divider.cameo",
        "--depth",
        "8",
    ]);
    assert_eq!(code, 0, "divider.cameo failed:\n{stdout}\n{stderr}");
    assert!(stdout.contains("PROVED"), "{stdout}");
    assert!(stdout.contains("REACHED"), "{stdout}");
}

#[test]
fn cameo_formal_roundtrip_all_example_vfc_contracts() {
    fn collect_vfc(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_dir() {
                    collect_vfc(&p, out);
                } else if p.extension().and_then(|e| e.to_str()) == Some("vfc") {
                    out.push(p);
                }
            }
        }
    }
    let mut files = Vec::new();
    collect_vfc(&repo_root().join("examples"), &mut files);
    files.sort();
    assert!(
        files.len() >= 100,
        "expected >= 100 example .vfc files, found {}",
        files.len()
    );

    let mut failures = Vec::new();
    for path in &files {
        let src = std::fs::read_to_string(path).expect("read vfc");
        let parsed = match vf_dsl::parse_contract(&src) {
            Ok(s) => s,
            Err(e) => {
                failures.push(format!("{}: parse .vfc failed: {e}", path.display()));
                continue;
            }
        };
        let cameo_src = vf_cameo::emit_cameo(&parsed);
        match vf_cameo::parse_spec_str(&cameo_src, Some("roundtrip.cameo")) {
            Ok(rt) => {
                if rt.name != parsed.name
                    || rt.target_module != parsed.target_module
                    || rt.invariants.len() != parsed.invariants.len()
                    || rt.requires.len() != parsed.requires.len()
                    || rt.covers.len() != parsed.covers.len()
                    || rt.operations.len() != parsed.operations.len()
                    || rt.lemmas.len() != parsed.lemmas.len()
                    || rt.lets.len() != parsed.lets.len()
                    || rt.fairs.len() != parsed.fairs.len()
                    || rt.eventuallys.len() != parsed.eventuallys.len()
                    || rt.xfrees.len() != parsed.xfrees.len()
                    || rt.secures.len() != parsed.secures.len()
                {
                    failures.push(format!(
                        "{}: Cameo.Formal round-trip item count mismatch",
                        path.display()
                    ));
                }
            }
            Err(e) => {
                failures.push(format!(
                    "{}: parse emitted .cameo failed: {e}\n--- emitted ---\n{cameo_src}",
                    path.display()
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "Cameo.Formal round-trip failed on {}/{} .vfc files:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n\n")
    );
}
