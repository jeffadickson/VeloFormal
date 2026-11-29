use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn run_vf(args: &[&str]) -> (i32, String) {
    let bin = env!("CARGO_BIN_EXE_veloformal");
    let out = Command::new(bin)
        .current_dir(repo_root())
        .args(args)
        .output()
        .expect("failed to execute veloformal");
    let code = out.status.code().unwrap_or(-1);
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (code, combined)
}

#[test]
fn zipcpu_01_counter_and_02_pastassert() {
    // Exercise 01: original counter.sby catches uninitialized counter at cycle 0
    let (code, out) = run_vf(&["sby", "examples/25_zipcpu_formal/01_counter/counter.sby"]);
    assert_ne!(code, 0, "original uninit counter.sby should fail BMC:\n{out}");
    assert!(out.contains("violated at cycle 0"), "{out}");

    // Exercise 01 fixed + .vfc contract + 4-gate Trust Audit
    let (code, out) = run_vf(&[
        "contract",
        "examples/25_zipcpu_formal/01_counter/counter_fixed.v",
        "--spec",
        "examples/25_zipcpu_formal/01_counter/counter.vfc",
        "--depth",
        "25",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "01_counter .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");

    let (code, out) = run_vf(&[
        "audit",
        "examples/25_zipcpu_formal/01_counter/counter_fixed.v",
        "--spec",
        "examples/25_zipcpu_formal/01_counter/counter.vfc",
    ]);
    assert_eq!(code, 0, "01_counter audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");

    // Exercise 02: F_TESTID=1 fails at cycle 0; F_TESTID=4 proves; .vfc proves with auto hist_valid
    let (code, out) = run_vf(&["sby", "examples/25_zipcpu_formal/02_pastassert/pastassert.sby"]);
    assert_ne!(code, 0, "pastassert F_TESTID=1 should fail cycle-0 $past:\n{out}");
    assert!(out.contains("violated at cycle 0"), "{out}");

    let (code, out) = run_vf(&[
        "prove",
        "examples/25_zipcpu_formal/02_pastassert/pastassert.v",
        "-G",
        "F_TESTID=4",
    ]);
    assert_eq!(code, 0, "pastassert F_TESTID=4 failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");

    let (code, out) = run_vf(&[
        "contract",
        "examples/25_zipcpu_formal/02_pastassert/pastassert.v",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/02_pastassert/pastassert.vfc",
        "--depth",
        "25",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "02_pastassert .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");
}

#[test]
fn zipcpu_03_busyctr_04_dblpipe_05_lfsr_equiv() {
    // Exercise 03: busyctr .vfc + Trust Audit
    let (code, out) = run_vf(&[
        "contract",
        "examples/25_zipcpu_formal/03_busyctr/busyctr.v",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/03_busyctr/busyctr.vfc",
        "--depth",
        "25",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "03_busyctr .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("NON-VACUOUS"), "{out}");

    let (code, out) = run_vf(&[
        "audit",
        "examples/25_zipcpu_formal/03_busyctr/busyctr.v",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/03_busyctr/busyctr.vfc",
    ]);
    assert_eq!(code, 0, "03_busyctr audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");

    // Exercise 04: dblpipe hierarchical .vfc + Trust Audit
    let (code, out) = run_vf(&[
        "contract",
        "examples/25_zipcpu_formal/04_dblpipe/lfsr_fib.v",
        "examples/25_zipcpu_formal/04_dblpipe/dblpipe.v",
        "--top",
        "dblpipe",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/04_dblpipe/dblpipe.vfc",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "04_dblpipe .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("NON-VACUOUS"), "{out}");

    // Exercise 05: Fibonacci vs Galois LFSR equivalence via PDR (both native & .vfc)
    let (code, out) = run_vf(&[
        "prove",
        "examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_fib.v",
        "examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_gal.v",
        "examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_equiv.v",
        "--top",
        "lfsr_equiv",
        "--engine",
        "pdr",
    ]);
    assert_eq!(code, 0, "05_lfsr_equiv native PDR failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");

    let (code, out) = run_vf(&[
        "contract",
        "examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_fib.v",
        "examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_gal.v",
        "examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_equiv.v",
        "--top",
        "lfsr_equiv",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/05_lfsr_equiv/lfsr_equiv.vfc",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "05_lfsr_equiv .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("NON-VACUOUS"), "{out}");
}

#[test]
fn zipcpu_06_reqarb_and_07_wbpriarbiter() {
    let (code, out) = run_vf(&[
        "audit",
        "examples/25_zipcpu_formal/06_reqarb/reqarb.v",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/06_reqarb/reqarb.vfc",
    ]);
    assert_eq!(code, 0, "06_reqarb audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");

    // Verify emit-sva roundtrip on ZipCpuReqArb
    let sva_out = std::env::temp_dir().join("vf_zipcpu_reqarb_sva.sv");
    let (code, out) = run_vf(&[
        "emit-sva",
        "examples/25_zipcpu_formal/06_reqarb/reqarb.vfc",
        "--rtl",
        "examples/25_zipcpu_formal/06_reqarb/reqarb.v",
        "-o",
        sva_out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "06_reqarb emit-sva failed:\n{out}");
    let (code, out) = run_vf(&[
        "prove",
        "examples/25_zipcpu_formal/06_reqarb/reqarb.v",
        sva_out.to_str().unwrap(),
        "--top",
        "reqarb",
    ]);
    let _ = std::fs::remove_file(&sva_out);
    assert_eq!(code, 0, "06_reqarb emitted SVA prove failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");

    // Exercise 07: Wishbone Priority Arbiter .vfc + Trust Audit
    let (code, out) = run_vf(&[
        "audit",
        "examples/25_zipcpu_formal/07_wbpriarbiter/wbpriarbiter.v",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/07_wbpriarbiter/wbpriarbiter.vfc",
    ]);
    assert_eq!(code, 0, "07_wbpriarbiter audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");
}

#[test]
fn zipcpu_08_kitest_09_dblshift_10_axis18() {
    // 08: kitest PDR on original + .vfc contract
    let (code, out) = run_vf(&[
        "prove",
        "examples/25_zipcpu_formal/08_kitest/kitest.v",
        "--engine",
        "pdr",
    ]);
    assert_eq!(code, 0, "08_kitest PDR failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");

    let (code, out) = run_vf(&[
        "contract",
        "examples/25_zipcpu_formal/08_kitest/kitest.v",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/08_kitest/kitest.vfc",
        "--depth",
        "20",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "08_kitest .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");

    // 09: dblshift Quiz #11 PDR on original + .vfc 100% mutation Trust Audit
    let (code, out) = run_vf(&[
        "prove",
        "examples/25_zipcpu_formal/09_dblshift/dblshift.v",
        "--engine",
        "pdr",
    ]);
    assert_eq!(code, 0, "09_dblshift PDR failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");

    let (code, out) = run_vf(&[
        "audit",
        "examples/25_zipcpu_formal/09_dblshift/dblshift.v",
        "--spec",
        "examples/25_zipcpu_formal/09_dblshift/dblshift.vfc",
    ]);
    assert_eq!(code, 0, "09_dblshift audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");

    // 10: axis18 native multiclock .sby (prf + cvr) AND .vfc + Trust Audit
    let (code, out) = run_vf(&["sby", "examples/25_zipcpu_formal/10_axis18/axis18.sby"]);
    assert_eq!(code, 0, "10_axis18 native .sby failed:\n{out}");
    assert!(
        out.contains("SBY [prf] PASS") && out.contains("SBY [cvr] PASS"),
        "{out}"
    );

    let (code, out) = run_vf(&[
        "audit",
        "examples/25_zipcpu_formal/10_axis18/axis18.v",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/10_axis18/axis18.vfc",
    ]);
    assert_eq!(code, 0, "10_axis18 audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");
}

#[test]
fn zipcpu_11_sfifo_native_and_vfc_scoreboard() {
    // Original ZipCPU 16-entry sfifo.v with manual 2-value $anyconst contract proves at k=1!
    let (code, out) = run_vf(&["prove", "examples/25_zipcpu_formal/11_sfifo/sfifo.v"]);
    assert_eq!(code, 0, "11_sfifo native prove failed:\n{out}");
    assert!(out.contains("PROVED"), "{out}");

    // Original ZipCPU sfifo.v cover witnesses (LGFLEN=2)
    let (code, out) = run_vf(&[
        "cover",
        "examples/25_zipcpu_formal/11_sfifo/sfifo.v",
        "-G",
        "LGFLEN=2",
        "--depth",
        "12",
    ]);
    assert_eq!(code, 0, "11_sfifo native cover failed:\n{out}");
    assert!(out.contains("COVER REACHED"), "{out}");

    // VeloFormal 14-line .vfc `use fifo_scoreboard(...)` proves on unmodified ZipCPU sfifo.v!
    let (code, out) = run_vf(&[
        "contract",
        "examples/25_zipcpu_formal/11_sfifo/sfifo.v",
        "-G",
        "LGFLEN=2",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/11_sfifo/sfifo.vfc",
        "--engine",
        "pdr",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "11_sfifo .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");
}

#[test]
fn zipcpu_12_pitfalls_contradiction_skynet_ctr17_areset() {
    // 12a: Contradiction ("n == n + 1") passes SBY vacuously, but VeloFormal vacuity & audit reject it!
    let (code, out) = run_vf(&["sby", "examples/25_zipcpu_formal/12_pitfalls/contradiction.sby"]);
    assert_eq!(code, 0, "contradiction.sby should pass vacuously:\n{out}");
    assert!(out.contains("SBY [default] PASS"), "{out}");

    let (code, out) = run_vf(&["audit", "examples/25_zipcpu_formal/12_pitfalls/contradiction.v"]);
    assert_ne!(code, 0, "audit MUST reject vacuous contradiction.v:\n{out}");
    assert!(out.contains("AUDIT REJECTED") && out.contains("VACUOUS"), "{out}");

    // 12b: Skynet — naive .sby passes circularly, while blackbox `compose` catches cyberdyne_systems!
    let (code, out) = run_vf(&["sby", "examples/25_zipcpu_formal/12_pitfalls/skynet.sby"]);
    assert_eq!(code, 0, "skynet.sby should run both tasks:\n{out}");
    assert!(out.contains("SBY [submodule] PASS") && out.contains("SBY [parent] PASS"), "{out}");

    let (code, out) = run_vf(&[
        "compose",
        "examples/25_zipcpu_formal/12_pitfalls/skynet.v",
        "--top",
        "cyberdyne_systems",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/12_pitfalls/cyberdyne.vfc",
        "--sub",
        "determine_fate_of_humanity=examples/25_zipcpu_formal/12_pitfalls/skynet.v:skynet:examples/25_zipcpu_formal/12_pitfalls/skynet.vfc",
    ]);
    assert_ne!(code, 0, "compose MUST catch cyberdyne_systems violating skynet require:\n{out}");
    assert!(
        out.contains("PROVED   [compose:leaf]") && out.contains("FAILED   [compose:top]"),
        "{out}"
    );

    // 12c: areset native $global_clock + multiclock .sby (prove + cover), plus ctr17 & areset .vfc
    let (code, out) = run_vf(&["sby", "examples/25_zipcpu_formal/12_pitfalls/areset.sby"]);
    assert_eq!(code, 0, "areset.sby native multiclock failed:\n{out}");
    assert!(
        out.contains("SBY [prove] PASS") && out.contains("SBY [cover] PASS"),
        "{out}"
    );

    let (code, out) = run_vf(&[
        "contract",
        "examples/25_zipcpu_formal/12_pitfalls/ctr17.v",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/12_pitfalls/ctr17.vfc",
        "--vacuity",
    ]);
    assert_eq!(code, 0, "ctr17 .vfc failed:\n{out}");
    assert!(out.contains("PROVED") && out.contains("REACHED") && out.contains("NON-VACUOUS"), "{out}");

    let (code, out) = run_vf(&[
        "audit",
        "examples/25_zipcpu_formal/12_pitfalls/areset.v",
        "--no-formal",
        "--spec",
        "examples/25_zipcpu_formal/12_pitfalls/areset.vfc",
    ]);
    assert_eq!(code, 0, "areset audit failed:\n{out}");
    assert!(out.contains("AUDIT TRUSTWORTHY"), "{out}");
}

fn collect_vfc_files(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read dir") {
        let p = entry.unwrap().path();
        if p.is_dir() {
            collect_vfc_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("vfc") {
            out.push(p);
        }
    }
}

#[test]
fn all_example_vfc_files_are_commented_and_parse_cleanly() {
    let mut files = Vec::new();
    collect_vfc_files(&repo_root().join("examples"), &mut files);
    files.sort();
    assert!(
        files.len() >= 25,
        "expected >= 25 .vfc contracts across examples/, found {}",
        files.len()
    );
    for sp in &files {
        let src = std::fs::read_to_string(sp).expect("read .vfc");
        assert!(
            src.contains("//") || src.contains('#') || src.contains("/*"),
            "expected comments in {}",
            sp.display()
        );
        let (code, out) = run_vf(&["fmt", sp.to_str().unwrap()]);
        assert_eq!(
            code,
            0,
            "veloformal fmt (parse+format) failed on {}:\n{out}",
            sp.display()
        );
        assert!(
            out.contains("contract "),
            "unexpected fmt output for {}:\n{out}",
            sp.display()
        );
    }
}
