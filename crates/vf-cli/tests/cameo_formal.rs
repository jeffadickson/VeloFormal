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
