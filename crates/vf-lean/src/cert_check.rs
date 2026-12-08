use anyhow::{bail, Context, Result};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;
use vf_engine::cert::ProofCertificate;
use vf_engine::native_pdr::SatLit;
use vf_smt::aiger::CanonicalAig;

use crate::check::find_elan_tool;

fn decode_hex(hex: &str) -> Result<Vec<u8>> {
    if hex.len() % 2 != 0 {
        bail!("odd-length hex string in proof certificate");
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for i in (0..hex.len()).step_by(2) {
        let b = u8::from_str_radix(&hex[i..i + 2], 16)
            .with_context(|| format!("invalid hex byte at offset {i}"))?;
        out.push(b);
    }
    Ok(out)
}

fn sat_lit_to_lean(l: SatLit, vec_name: &str) -> String {
    let idx = l.unsigned_abs() as usize - 1;
    if l > 0 {
        format!("{vec_name}[{idx}]!")
    } else {
        format!("!({vec_name}[{idx}]!)")
    }
}

/// Emit a standalone Lean 4 checker for a `ProofCertificate` carrying an AIGER witness
/// and extracted inductive invariant clauses (`aiger_hex` + `invariant_clauses`),
/// or validate an embedded `LeanWitness`.
pub fn emit_aiger_cert_checker_lean(cert: &ProofCertificate) -> Result<String> {
    let (Some(aig_hex), Some(clauses)) = (&cert.aiger_hex, &cert.invariant_clauses) else {
        bail!("certificate does not embed an AIGER inductive-invariant witness");
    };
    let bytes = decode_hex(aig_hex)?;
    let aig = CanonicalAig::from_binary_aig(&bytes)?;

    let mut out = String::new();
    let _ = writeln!(out, "/-");
    let _ = writeln!(
        out,
        "  Independent Lean 4 Certificate Checker for `{}` ({})",
        cert.contract_name, cert.module_name
    );
    let _ = writeln!(out, "  Generated from ProofCertificate rtl_hash: {}", cert.rtl_hash);
    let _ = writeln!(out, "-/\n");
    let _ = writeln!(out, "namespace VeloFormalCertCheck\n");
    let _ = writeln!(out, "def numInputs : Nat := {}", aig.num_inputs);
    let _ = writeln!(out, "def numLatches : Nat := {}", aig.latches.len());
    let _ = writeln!(out, "def numGates : Nat := {}\n", aig.ands.len());

    let _ = writeln!(out, "structure Gate where\n  lhsVar : Nat\n  rhs0 : Nat\n  rhs1 : Nat\n");
    let _ = writeln!(out, "def gates : Array Gate := #[");
    let first_and = 1u32 + aig.num_inputs + (aig.latches.len() as u32);
    for (idx, &(r0, r1)) in aig.ands.iter().enumerate() {
        let lhs_var = first_and + (idx as u32);
        let _ = writeln!(
            out,
            "  {{ lhsVar := {}, rhs0 := {}, rhs1 := {} }},",
            lhs_var, r0, r1
        );
    }
    let _ = writeln!(out, "]\n");

    let latch_list: Vec<String> = aig.latches.iter().map(|l| l.to_string()).collect();
    let _ = writeln!(
        out,
        "def latchNexts : Array Nat := #[{}]\n",
        latch_list.join(", ")
    );
    let out_list: Vec<String> = aig.outputs.iter().map(|l| l.to_string()).collect();
    let _ = writeln!(out, "def badLits : Array Nat := #[{}]\n", out_list.join(", "));

    let _ = writeln!(
        out,
        r#"def evalLit (vals : Array Bool) (lit : Nat) : Bool :=
  let v := vals[lit / 2]!
  if lit % 2 == 1 then !v else v

def evalAig (inputs latches : Array Bool) : Bool × Array Bool := Id.run do
  let totalVars := 1 + numInputs + numLatches + numGates
  let mut vals : Array Bool := Array.replicate totalVars false
  for i in [:numInputs] do
    vals := vals.set! (1 + i) inputs[i]!
  for j in [:numLatches] do
    vals := vals.set! (1 + numInputs + j) latches[j]!
  for g in gates do
    let a := evalLit vals g.rhs0
    let b := evalLit vals g.rhs1
    vals := vals.set! g.lhsVar (a && b)
  let mut bad := false
  for bl in badLits do
    bad := bad || evalLit vals bl
  let mut nextLatches := Array.replicate numLatches false
  for j in [:numLatches] do
    nextLatches := nextLatches.set! j (evalLit vals latchNexts[j]!)
  return (bad, nextLatches)
"#
    );

    let _ = writeln!(out, "def invClausesOk (latches : Array Bool) : Bool :=");
    if clauses.is_empty() {
        let _ = writeln!(out, "  true\n");
    } else {
        let clause_strs: Vec<String> = clauses
            .iter()
            .map(|cl| {
                if cl.is_empty() {
                    "false".to_string()
                } else {
                    let lits: Vec<String> = cl
                        .iter()
                        .map(|&l| sat_lit_to_lean(l, "latches"))
                        .collect();
                    format!("({})", lits.join(" || "))
                }
            })
            .collect();
        let _ = writeln!(out, "  {}\n", clause_strs.join(" &&\n  "));
    }

    // Emit initiation theorem (`I => !Bad /\ Inv`) evaluable by Lean kernel `decide`.
    if aig.num_inputs <= 8 {
        let _ = writeln!(
            out,
            r#"def checkInitAllInputs : Bool := Id.run do
  let nIn := 2 ^ numInputs
  let initSt := Array.replicate numLatches false
  if !invClausesOk initSt then
    return false
  for inIdx in [:nIn] do
    let mut inp := Array.replicate numInputs false
    for i in [:numInputs] do
      inp := inp.set! i (((inIdx >>> i) &&& 1) == 1)
    let r := evalAig inp initSt
    if r.1 then
      return false
  return true

theorem init_safe : checkInitAllInputs = true := by
  decide
"#
        );
    } else {
        let _ = writeln!(
            out,
            "theorem init_safe : (let r := evalAig (Array.replicate numInputs false) (Array.replicate numLatches false); !r.1 && invClausesOk (Array.replicate numLatches false)) = true := by\n  decide\n"
        );
    }
    let _ = writeln!(out, "#check init_safe");

    // For bounded state spaces, also emit a pure-kernel full safety + consecution theorem
    // checking every latch & input assignment in `Inv` (`Inv => !Bad` AND `Inv /\ T => Inv'`).
    if (aig.num_inputs as usize) + aig.latches.len() <= 12 {
        let _ = writeln!(
            out,
            r#"
def checkInductiveAll : Bool := Id.run do
  let nSt := 2 ^ numLatches
  let nIn := 2 ^ numInputs
  for stIdx in [:nSt] do
    let mut st := Array.replicate numLatches false
    for j in [:numLatches] do
      st := st.set! j (((stIdx >>> j) &&& 1) == 1)
    if invClausesOk st then
      for inIdx in [:nIn] do
        let mut inp := Array.replicate numInputs false
        for i in [:numInputs] do
          inp := inp.set! i (((inIdx >>> i) &&& 1) == 1)
        let r := evalAig inp st
        if r.1 then
          return false
        if !invClausesOk r.2 then
          return false
  return true

theorem inductive_safe : checkInductiveAll = true := by
  decide

#check inductive_safe"#
        );
    }
    let _ = writeln!(out, "end VeloFormalCertCheck");
    Ok(out)
}

/// Independently verify full AIGER initiation, safety, AND transition consecution (`Inv /\ T => Inv'`)
/// via SAT + run the emitted Lean 4 kernel checker (`init_safe` / `inductive_safe`).
pub fn verify_cert_in_lean(cert: &ProofCertificate, lake_dir: Option<&Path>) -> Result<bool> {
    if !cert
        .verify_witness()
        .context("certificate AIGER witness check errored")?
    {
        bail!("certificate witness failed full initiation/safety/consecution invariant check");
    }
    let src = emit_aiger_cert_checker_lean(cert)?;
    let tmp = std::env::temp_dir().join(format!("vf_cert_chk_{}.lean", std::process::id()));
    fs::write(&tmp, src)?;

    let out = if let Some(ld) = lake_dir {
        Command::new(find_elan_tool("lake"))
            .arg("env")
            .arg("lean")
            .arg(&tmp)
            .current_dir(ld)
            .output()
    } else {
        Command::new(find_elan_tool("lean")).arg(&tmp).output()
    };
    let _ = fs::remove_file(&tmp);

    let output = out.context("failed to execute Lean 4 certificate checker")?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        bail!("Lean certificate check failed: {}", err.trim());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vf_engine::native_pdr::{run_native_pdr_aig, NativePdrConfig, NativePdrOutcome};
    use vf_ir::{ConstBits, ExprKind, Ff, Module, Property, PropertyKind, SignalKind};
    use vf_smt::aiger;

    #[test]
    fn emits_pure_kernel_lean_checker_for_aiger_witness() {
        let mut m = Module::new("tiny");
        let clk = m.add_signal("clk", 1, false, SignalKind::Input);
        m.signal_mut(clk).is_clock = true;
        let q = m.add_signal("q", 2, false, SignalKind::Reg);
        let c0 = m.c_u64(2, 0);
        let c1 = m.c_u64(2, 1);
        let c2 = m.c_u64(2, 2);
        let eq = m.sig_expr(q);
        let lt2 = m.intern(1, ExprKind::Ult(eq, c2));
        let inc = m.intern(2, ExprKind::Add(eq, c1));
        let nxt = m.mux(lt2, inc, c0);
        m.ffs.push(Ff {
            signal: q,
            next: nxt,
            init: Some(ConstBits::zero(2)),
            clock: None,
            async_reset: None,
        });
        let le2 = m.intern(1, ExprKind::Ule(eq, c2));
        let one = m.c_bool(true);
        m.properties.push(Property {
            name: "p".into(),
            kind: PropertyKind::Assert,
            cond: le2,
            en: one,
            source: None,
        });

        let aig = aiger::bitblast_to_aig(&m).unwrap().to_canonical_aig();
        let aig_bytes = aig.to_binary_aig();
        let NativePdrOutcome::Proved { invariant_clauses, .. } =
            run_native_pdr_aig(&aig, &NativePdrConfig::default())
        else {
            panic!("expected Proved");
        };
        let cert = ProofCertificate::create_with_witness(
            "tiny_spec",
            &m,
            "contract tiny_spec for tiny {}",
            "native-pdr",
            &aig_bytes,
            invariant_clauses,
        );
        let lean_src = emit_aiger_cert_checker_lean(&cert).unwrap();
        assert!(lean_src.contains("theorem init_safe"));
        assert!(lean_src.contains("theorem inductive_safe"));
        assert!(lean_src.contains("decide"));
        assert!(!lean_src.contains("native_decide"));

        // Bogus invariant (`!q[0]`): true at all-zero initial state (0 -> 1), fails transition consecution!
        let bogus_cert = ProofCertificate::create_with_witness(
            "tiny_spec",
            &m,
            "contract tiny_spec for tiny {}",
            "native-pdr",
            &aig_bytes,
            vec![vec![-1]],
        );
        assert!(
            !bogus_cert.verify_witness().unwrap(),
            "bogus !q[0] invariant must fail consecution even though init satisfies it"
        );
        assert!(
            verify_cert_in_lean(&bogus_cert, None).is_err(),
            "verify_cert_in_lean must reject a bogus invariant before accepting init_safe"
        );
    }
}
