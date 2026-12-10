use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use vf_ir::Module;

/// Deterministic 128-bit FNV-1a structural hash of a COI-pruned `Module` + verification tag.
pub fn content_hash_hex(data: &[u8]) -> String {
    // Dual independent 64-bit FNV-1a lanes for collision-resistant 128-bit fingerprint.
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4;
    for &b in data {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x100000001b3);
        h2 = h2.wrapping_mul(0x100000001b3);
        h2 ^= u64::from(b);
    }
    format!("{h1:016x}{h2:016x}")
}

pub fn module_fingerprint(m: &Module, tag: &str) -> String {
    let mut pruned = m.clone();
    vf_ir::passes::coi_prune(&mut pruned);
    // Preserve declaration & write-priority ordering in `dump_module` (now includes meminit,
    // indexed memwr#/comb_memwr#, and prop_clocks).
    let dump = vf_ir::fmt::dump_module(&pruned);
    let payload = format!("vf-v{}|{tag}|{dump}", env!("CARGO_PKG_VERSION"));
    content_hash_hex(payload.as_bytes())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedVerdict {
    pub engine: String,
    pub k: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CacheFile {
    entries: HashMap<String, CachedVerdict>,
}

/// Content-addressed incremental proof cache stored in `.vf-cache/proofs.json`.
pub struct ProofCache {
    path: PathBuf,
    data: CacheFile,
}

static CACHE_IO_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static CACHE_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl ProofCache {
    pub fn open(dir: &Path) -> Self {
        let _guard = CACHE_IO_LOCK.lock().ok();
        let path = dir.join("proofs.json");
        let data = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self { path, data }
    }

    pub fn get(&self, key: &str) -> Option<&CachedVerdict> {
        self.data.entries.get(key)
    }

    pub fn insert(&mut self, key: String, verdict: CachedVerdict) -> Result<()> {
        let _guard = CACHE_IO_LOCK.lock().ok();
        // Reload latest on-disk entries before merging so concurrent workers never clobber entries.
        if let Ok(existing_str) = fs::read_to_string(&self.path) {
            if let Ok(existing) = serde_json::from_str::<CacheFile>(&existing_str) {
                for (k, v) in existing.entries {
                    self.data.entries.entry(k).or_insert(v);
                }
            }
        }
        self.data.entries.insert(key, verdict);
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let seq = CACHE_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_path = self
            .path
            .with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
        fs::write(&tmp_path, serde_json::to_string_pretty(&self.data)?)?;
        if fs::rename(&tmp_path, &self.path).is_err() {
            let _ = fs::remove_file(&self.path);
            let _ = fs::rename(&tmp_path, &self.path);
        }
        Ok(())
    }
}
