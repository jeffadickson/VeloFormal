use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use vf_ir::Module;
use vf_smt::aiger::CanonicalAig;

use crate::cache::{content_hash_hex, module_fingerprint};
use crate::native_pdr::{verify_aiger_inductive_invariant, SatLit};

/// Metadata binding a machine-checked Lean 4 theorem witness inside a ProofCertificate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeanWitness {
    pub theorem: String,
    pub module: String,
    pub lean_version: String,
    pub file_sha256: String,
    pub axioms: Vec<String>,
    #[serde(default)]
    pub allow_bv_decide: bool,
}

/// Signed/hashed formal proof certificate enabling both sound assume-guarantee composition
/// and independently checkable inductive-invariant witness verification (ISO 26262 / DO-254).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProofCertificate {
    pub version: u32,
    pub tool_version: String,
    pub contract_name: String,
    pub module_name: String,
    pub rtl_hash: String,
    pub contract_hash: String,
    pub verdict: String,
    pub engine: String,
    pub timestamp_unix: u64,
    pub integrity_mac: String,
    /// Optional canonical binary AIGER problem circuit (hex-encoded) for independent witness checking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aiger_hex: Option<String>,
    /// Optional inductive invariant clauses over 1-based signed latch indices (`Inv := ¬Bad ∧ clauses`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invariant_clauses: Option<Vec<Vec<SatLit>>>,
    /// Optional Lean 4 theorem witness & kernel axiom audit record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lean_witness: Option<LeanWitness>,
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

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

impl ProofCertificate {
    pub fn create(
        contract_name: impl Into<String>,
        module: &Module,
        contract_source: &str,
        verdict: impl Into<String>,
        engine: impl Into<String>,
    ) -> Self {
        let contract_name = contract_name.into();
        let module_name = module.name.clone();
        let rtl_hash = module_fingerprint(module, "cert-rtl");
        let contract_hash = content_hash_hex(contract_source.as_bytes());
        let verdict = verdict.into();
        let engine = engine.into();
        let timestamp_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut cert = Self {
            version: 1,
            tool_version: env!("CARGO_PKG_VERSION").to_string(),
            contract_name,
            module_name,
            rtl_hash,
            contract_hash,
            verdict,
            engine,
            timestamp_unix,
            integrity_mac: String::new(),
            aiger_hex: None,
            invariant_clauses: None,
            lean_witness: None,
        };
        cert.integrity_mac = cert.compute_mac();
        cert
    }

    /// Create a self-contained checkable proof certificate embedding both the canonical binary AIGER
    /// circuit and the extracted inductive invariant witness clauses.
    pub fn create_with_witness(
        contract_name: impl Into<String>,
        module: &Module,
        contract_source: &str,
        engine: impl Into<String>,
        aig_bytes: &[u8],
        invariant_clauses: Vec<Vec<SatLit>>,
    ) -> Self {
        let mut cert = Self::create(contract_name, module, contract_source, "PROVED", engine);
        cert.aiger_hex = Some(encode_hex(aig_bytes));
        cert.invariant_clauses = Some(invariant_clauses);
        cert.integrity_mac = cert.compute_mac();
        cert
    }

    /// Create a proof certificate backed by a kernel-checked Lean 4 theorem witness.
    pub fn create_with_lean_witness(
        contract_name: impl Into<String>,
        module: &Module,
        contract_source: &str,
        engine: impl Into<String>,
        lean_witness: LeanWitness,
    ) -> Self {
        let mut cert = Self::create(contract_name, module, contract_source, "PROVED", engine);
        cert.lean_witness = Some(lean_witness);
        cert.integrity_mac = cert.compute_mac();
        cert
    }

    fn compute_mac(&self) -> String {
        let witness_tag = match (&self.aiger_hex, &self.invariant_clauses) {
            (Some(aig), Some(cl)) => format!(
                "|{}|{}",
                content_hash_hex(aig.as_bytes()),
                content_hash_hex(serde_json::to_string(cl).unwrap_or_default().as_bytes())
            ),
            _ => String::new(),
        };
        let lean_tag = match &self.lean_witness {
            Some(lw) => format!(
                "|lean:{}",
                content_hash_hex(serde_json::to_string(lw).unwrap_or_default().as_bytes())
            ),
            None => String::new(),
        };
        let payload = format!(
            "v{}|{}|{}|{}|{}|{}|{}|{}|{}{}{}",
            self.version,
            self.tool_version,
            self.contract_name,
            self.module_name,
            self.rtl_hash,
            self.contract_hash,
            self.verdict,
            self.engine,
            self.timestamp_unix,
            witness_tag,
            lean_tag
        );
        content_hash_hex(payload.as_bytes())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        fs::write(path, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("failed to write proof certificate {}", path.display()))
    }

    pub fn load_and_verify(
        path: &Path,
        expected_contract_source: Option<&str>,
    ) -> Result<Self> {
        Self::load_and_verify_with_rtl_hash(path, expected_contract_source, None)
    }

    pub fn load_and_verify_with_rtl_hash(
        path: &Path,
        expected_contract_source: Option<&str>,
        expected_rtl_module: Option<&Module>,
    ) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("failed to read proof certificate {}", path.display()))?;
        let cert: Self = serde_json::from_str(&text)
            .with_context(|| format!("invalid proof certificate JSON in {}", path.display()))?;
        if cert.integrity_mac != cert.compute_mac() {
            bail!(
                "proof certificate '{}' failed integrity verification (tampered or corrupted)",
                path.display()
            );
        }
        if cert.verdict != "PROVED" {
            bail!(
                "proof certificate '{}' has verdict '{}' (only unbounded PROVED certificates may be composed as assumptions!)",
                path.display(),
                cert.verdict
            );
        }
        if let Some(src) = expected_contract_source {
            let h = content_hash_hex(src.as_bytes());
            if cert.contract_hash != h {
                bail!(
                    "proof certificate '{}' does not match current contract hash (stale certificate)",
                    path.display()
                );
            }
        }
        if let Some(m) = expected_rtl_module {
            let expected = module_fingerprint(m, "cert-rtl");
            if cert.rtl_hash != expected {
                bail!(
                    "proof certificate '{}' RTL hash '{}' does not match current RTL hash '{}' (stale RTL)",
                    path.display(),
                    cert.rtl_hash,
                    expected
                );
            }
        }
        Ok(cert)
    }

    /// Independently check the embedded AIGER + inductive invariant witness (all 3 obligations:
    /// initiation, safety consecution, and invariant-clause consecution).
    /// Returns `Ok(true)` if witness is present and mathematically valid, `Ok(false)` if invalid.
    pub fn verify_witness(&self) -> Result<bool> {
        let (Some(aig_hex), Some(clauses)) = (&self.aiger_hex, &self.invariant_clauses) else {
            bail!("certificate does not embed an AIGER inductive-invariant witness");
        };
        let bytes = decode_hex(aig_hex)?;
        let aig = CanonicalAig::from_binary_aig(&bytes)?;
        verify_aiger_inductive_invariant(&aig, clauses)
    }

    /// Strict witness verification bound to a concrete `vf_ir::Module`: verifies both that the
    /// certificate's RTL hash and embedded AIGER match `m`, AND that the inductive invariant holds.
    pub fn verify_witness_for_module(&self, m: &Module) -> Result<bool> {
        let expected_rtl = module_fingerprint(m, "cert-rtl");
        if self.rtl_hash != expected_rtl {
            bail!(
                "certificate RTL hash '{}' does not match module hash '{}'",
                self.rtl_hash,
                expected_rtl
            );
        }
        let (Some(aig_hex), Some(clauses)) = (&self.aiger_hex, &self.invariant_clauses) else {
            bail!("certificate does not embed an AIGER inductive-invariant witness");
        };
        let bytes = decode_hex(aig_hex)?;
        let expected_aig = vf_smt::aiger::bitblast_to_aig(m)?.to_binary_aig();
        if bytes != expected_aig {
            bail!("certificate embedded AIGER does not match the current module");
        }
        let aig = CanonicalAig::from_binary_aig(&bytes)?;
        verify_aiger_inductive_invariant(&aig, clauses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vf_ir::{ConstBits, ExprKind, Ff, Property, PropertyKind, SignalKind};

    fn dummy_module(val: u64) -> Module {
        let mut m = Module::new("m");
        let clk = m.add_signal("clk", 1, false, SignalKind::Input);
        m.signal_mut(clk).is_clock = true;
        let q = m.add_signal("q", 4, false, SignalKind::Reg);
        let c = m.c_u64(4, val);
        m.ffs.push(Ff {
            signal: q,
            next: c,
            init: Some(ConstBits::zero(4)),
            clock: None,
            async_reset: None,
        });
        let eq_q = m.sig_expr(q);
        let eq = m.intern(1, ExprKind::Eq(eq_q, c));
        let one = m.c_bool(true);
        m.properties.push(Property {
            name: "p".into(),
            kind: PropertyKind::Assert,
            cond: eq,
            en: one,
            source: None,
        });
        m
    }

    #[test]
    fn cert_rtl_hash_and_lean_witness_mac_tamper_rejected() {
        let dir = std::env::temp_dir().join(format!("vf_cert_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let p = dir.join("test.vfcert");
        let m1 = dummy_module(1);
        let m2 = dummy_module(2);
        let mut cert = ProofCertificate::create_with_lean_witness(
            "c",
            &m1,
            "contract c {}",
            "lean4",
            LeanWitness {
                theorem: "CDCForge.pulse_conservation".into(),
                module: "CDCForge.PulseSync".into(),
                lean_version: "4.36.0".into(),
                file_sha256: "abc".into(),
                axioms: vec!["propext".into()],
                allow_bv_decide: false,
            },
        );
        cert.save(&p).unwrap();

        // Matching contract + matching RTL passes.
        assert!(ProofCertificate::load_and_verify_with_rtl_hash(
            &p,
            Some("contract c {}"),
            Some(&m1)
        )
        .is_ok());
        // Mismatched RTL must be rejected even if contract matches.
        assert!(ProofCertificate::load_and_verify_with_rtl_hash(
            &p,
            Some("contract c {}"),
            Some(&m2)
        )
        .is_err());

        // Tampering with lean_witness theorem must invalidate integrity MAC.
        cert.lean_witness.as_mut().unwrap().theorem = "CDCForge.fake".into();
        cert.save(&p).unwrap();
        assert!(ProofCertificate::load_and_verify(&p, Some("contract c {}")).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
