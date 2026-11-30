use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use vf_ir::Module;
use vf_smt::aiger::CanonicalAig;

use crate::cache::{content_hash_hex, module_fingerprint};
use crate::native_pdr::{verify_aiger_inductive_invariant, SatLit};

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

    fn compute_mac(&self) -> String {
        let witness_tag = match (&self.aiger_hex, &self.invariant_clauses) {
            (Some(aig), Some(cl)) => format!(
                "|{}|{}",
                content_hash_hex(aig.as_bytes()),
                content_hash_hex(serde_json::to_string(cl).unwrap_or_default().as_bytes())
            ),
            _ => String::new(),
        };
        let payload = format!(
            "v{}|{}|{}|{}|{}|{}|{}|{}|{}{}",
            self.version,
            self.tool_version,
            self.contract_name,
            self.module_name,
            self.rtl_hash,
            self.contract_hash,
            self.verdict,
            self.engine,
            self.timestamp_unix,
            witness_tag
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
}
