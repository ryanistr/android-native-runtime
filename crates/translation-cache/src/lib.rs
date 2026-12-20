pub mod sha256;

use application_storage::app_storage::{AppStorageError, AppStorageStore};
use application_storage::db::StateDb;
use application_storage::layout::StorageLayout;
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn write_atomic(dest: &Path, data: &[u8]) -> std::io::Result<()> {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artifact");
    let tmp_path = dest.with_file_name(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));
    fs::write(&tmp_path, data)?;
    if let Err(e) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

pub use sha256::{sha256_bytes, sha256_hex};

/// Supported ARM64-to-x86-64 translation backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TranslationBackend {
    DynamicJit,
    HybridAot,
    QemuUser,
}

impl TranslationBackend {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DynamicJit => "dynamic_jit",
            Self::HybridAot => "hybrid_aot",
            Self::QemuUser => "qemu_user",
        }
    }
}

impl fmt::Display for TranslationBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TranslationBackend {
    type Err = TranslationCacheError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "dynamic_jit" | "DynamicJit" | "jit" => Ok(Self::DynamicJit),
            "hybrid_aot" | "HybridAot" | "aot" => Ok(Self::HybridAot),
            "qemu_user" | "QemuUser" | "qemu" => Ok(Self::QemuUser),
            other => Err(TranslationCacheError::InvalidBackend(other.to_string())),
        }
    }
}

#[derive(Debug, Error)]
pub enum TranslationCacheError {
    #[error("unknown translation backend: {0}")]
    InvalidBackend(String),
    #[error("invalid cache input: {0}")]
    InvalidInput(String),
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("application storage error: {0}")]
    AppStorage(#[from] AppStorageError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Parameters uniquely identifying a translated binary artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheKeyParams {
    pub package_name: String,
    pub binary_sha256: String,
    pub abi: String,
    pub backend: TranslationBackend,
    pub translator_version: Option<String>,
}

impl CacheKeyParams {
    pub fn new(
        package_name: impl Into<String>,
        binary_sha256: impl Into<String>,
        abi: impl Into<String>,
        backend: TranslationBackend,
    ) -> Self {
        Self {
            package_name: package_name.into(),
            binary_sha256: binary_sha256.into(),
            abi: abi.into(),
            backend,
            translator_version: None,
        }
    }

    pub fn with_translator_version(mut self, version: impl Into<String>) -> Self {
        self.translator_version = Some(version.into());
        self
    }

    /// Derive a deterministic 64-character SHA-256 hex cache key.
    pub fn derive_key(&self) -> Result<String, TranslationCacheError> {
        if self.package_name.trim().is_empty() {
            return Err(TranslationCacheError::InvalidInput(
                "package_name cannot be empty".into(),
            ));
        }
        if self.binary_sha256.trim().is_empty() {
            return Err(TranslationCacheError::InvalidInput(
                "binary_sha256 cannot be empty".into(),
            ));
        }
        if self.abi.trim().is_empty() {
            return Err(TranslationCacheError::InvalidInput(
                "abi cannot be empty".into(),
            ));
        }

        let ver = self.translator_version.as_deref().unwrap_or("");
        let canonical = format!(
            "pkg={}\0sha256={}\0abi={}\0backend={}\0ver={}",
            self.package_name,
            self.binary_sha256,
            self.abi,
            self.backend.as_str(),
            ver
        );
        Ok(sha256_hex(canonical.as_bytes()))
    }
}

/// Metadata stored for a cached translation artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEntry {
    pub key: String,
    pub package_name: String,
    pub abi: String,
    pub backend: TranslationBackend,
    pub artifact_path: PathBuf,
    pub created_at: String,
}

/// Retrieved cache entry together with its translated binary payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedArtifact {
    pub entry: CacheEntry,
    pub payload: Vec<u8>,
}

/// Aggregate cache metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheStats {
    pub entry_count: u64,
    pub total_bytes: u64,
    pub hits: u64,
    pub misses: u64,
}

/// Persistent incremental translation cache backed by `StateDb` (`translation_cache` table)
/// and per-app `translated/` directories under `StorageLayout`.
pub struct TranslationCacheStore<'a> {
    db: &'a StateDb,
    layout: &'a StorageLayout,
    hits: AtomicU64,
    misses: AtomicU64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedCounters {
    hits: u64,
    misses: u64,
}

impl<'a> TranslationCacheStore<'a> {
    pub fn new(db: &'a StateDb, layout: &'a StorageLayout) -> Self {
        let counters = Self::load_counters_from(layout);
        Self {
            db,
            layout,
            hits: AtomicU64::new(counters.hits),
            misses: AtomicU64::new(counters.misses),
        }
    }

    fn counters_path(layout: &StorageLayout) -> PathBuf {
        layout
            .state_db_path()
            .with_file_name("translation_cache_stats.json")
    }

    fn load_counters_from(layout: &StorageLayout) -> PersistedCounters {
        let path = Self::counters_path(layout);
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn persist_counters(&self) {
        let counters = PersistedCounters {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        };
        if let Ok(json) = serde_json::to_vec(&counters) {
            let _ = write_atomic(&Self::counters_path(self.layout), &json);
        }
    }

    fn record_hit(&self) {
        self.hits.fetch_add(1, Ordering::Relaxed);
        self.persist_counters();
    }

    fn record_miss(&self) {
        self.misses.fetch_add(1, Ordering::Relaxed);
        self.persist_counters();
    }

    /// Store a translated artifact on disk (`<translated>/<key>.bin`) and index it in SQLite.
    pub fn put(
        &self,
        params_key: &CacheKeyParams,
        payload: &[u8],
    ) -> Result<CacheEntry, TranslationCacheError> {
        let key = params_key.derive_key()?;
        let app_dirs = AppStorageStore::new(self.db, self.layout)
            .ensure_app_dirs(&params_key.package_name)?;
        let artifact_path = app_dirs.translated.join(format!("{key}.bin"));
        let checksum_path = app_dirs.translated.join(format!("{key}.sha256"));
        let payload_hash = sha256_hex(payload);
        write_atomic(&artifact_path, payload)?;
        write_atomic(&checksum_path, payload_hash.as_bytes())?;

        let created_at = Utc::now().to_rfc3339();
        let artifact_str = artifact_path.to_string_lossy().to_string();
        let backend_str = params_key.backend.as_str();

        self.db.conn().execute(
            "INSERT INTO translation_cache (key, package_name, abi, backend, artifact_path, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(key) DO UPDATE SET
               package_name = excluded.package_name,
               abi = excluded.abi,
               backend = excluded.backend,
               artifact_path = excluded.artifact_path,
               created_at = excluded.created_at",
            params![
                key,
                params_key.package_name,
                params_key.abi,
                backend_str,
                artifact_str,
                created_at,
            ],
        )?;

        Ok(CacheEntry {
            key,
            package_name: params_key.package_name.clone(),
            abi: params_key.abi.clone(),
            backend: params_key.backend,
            artifact_path,
            created_at,
        })
    }

    /// Look up a translated artifact, verifying the disk file exists and updating hit/miss stats.
    pub fn get(
        &self,
        params_key: &CacheKeyParams,
    ) -> Result<Option<CachedArtifact>, TranslationCacheError> {
        let key = params_key.derive_key()?;
        let row = self
            .db
            .conn()
            .query_row(
                "SELECT key, package_name, abi, backend, artifact_path, created_at
                 FROM translation_cache WHERE key = ?1",
                params![key],
                |r| {
                    let backend_str: String = r.get(3)?;
                    let artifact_str: String = r.get(4)?;
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        backend_str,
                        PathBuf::from(artifact_str),
                        r.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?;

        let Some((key, package_name, abi, backend_str, artifact_path, created_at)) = row else {
            self.record_miss();
            return Ok(None);
        };

        if !artifact_path.is_file() {
            // Stale index entry without disk artifact; clean up and record miss.
            let _ = self
                .db
                .conn()
                .execute("DELETE FROM translation_cache WHERE key = ?1", params![key]);
            self.record_miss();
            return Ok(None);
        }

        let payload = fs::read(&artifact_path)?;
        let checksum_path = artifact_path.with_extension("sha256");
        let expected_hash = fs::read_to_string(&checksum_path).ok();
        let integrity_ok = match expected_hash {
            Some(expected) => sha256_hex(&payload) == expected.trim(),
            None => false,
        };
        if !integrity_ok {
            let _ = fs::remove_file(&artifact_path);
            let _ = fs::remove_file(&checksum_path);
            let _ = self
                .db
                .conn()
                .execute("DELETE FROM translation_cache WHERE key = ?1", params![key]);
            self.record_miss();
            return Ok(None);
        }

        let backend = TranslationBackend::from_str(&backend_str)?;
        self.record_hit();

        Ok(Some(CachedArtifact {
            entry: CacheEntry {
                key,
                package_name,
                abi,
                backend,
                artifact_path,
                created_at,
            },
            payload,
        }))
    }

    /// Invalidate all cached translations for a package (e.g., on APK update).
    pub fn invalidate_package(&self, package_name: &str) -> Result<usize, TranslationCacheError> {
        let mut stmt = self
            .db
            .conn()
            .prepare("SELECT artifact_path FROM translation_cache WHERE package_name = ?1")?;
        let paths: Vec<PathBuf> = stmt
            .query_map(params![package_name], |r| {
                let p: String = r.get(0)?;
                Ok(PathBuf::from(p))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        for path in paths {
            let checksum_path = path.with_extension("sha256");
            if path.exists() {
                let _ = fs::remove_file(&path);
            }
            if checksum_path.exists() {
                let _ = fs::remove_file(&checksum_path);
            }
        }

        let deleted = self.db.conn().execute(
            "DELETE FROM translation_cache WHERE package_name = ?1",
            params![package_name],
        )?;
        Ok(deleted)
    }

    /// Invalidate all cached translations produced by a specific backend (e.g., on translator update).
    pub fn invalidate_backend(
        &self,
        backend: TranslationBackend,
    ) -> Result<usize, TranslationCacheError> {
        let backend_str = backend.as_str();
        let mut stmt = self
            .db
            .conn()
            .prepare("SELECT artifact_path FROM translation_cache WHERE backend = ?1")?;
        let paths: Vec<PathBuf> = stmt
            .query_map(params![backend_str], |r| {
                let p: String = r.get(0)?;
                Ok(PathBuf::from(p))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        for path in paths {
            let checksum_path = path.with_extension("sha256");
            if path.exists() {
                let _ = fs::remove_file(&path);
            }
            if checksum_path.exists() {
                let _ = fs::remove_file(&checksum_path);
            }
        }

        let deleted = self.db.conn().execute(
            "DELETE FROM translation_cache WHERE backend = ?1",
            params![backend_str],
        )?;
        Ok(deleted)
    }

    /// Return current entry count, total artifact bytes on disk, and hit/miss counters.
    pub fn stats(&self) -> Result<CacheStats, TranslationCacheError> {
        let mut stmt = self
            .db
            .conn()
            .prepare("SELECT artifact_path FROM translation_cache")?;
        let paths: Vec<PathBuf> = stmt
            .query_map([], |r| {
                let p: String = r.get(0)?;
                Ok(PathBuf::from(p))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let entry_count = paths.len() as u64;
        let mut total_bytes = 0u64;
        for path in paths {
            if let Ok(meta) = fs::metadata(path) {
                total_bytes = total_bytes.saturating_add(meta.len());
            }
        }

        Ok(CacheStats {
            entry_count,
            total_bytes,
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn sha256_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn backend_roundtrip_and_key_determinism() {
        for backend in [
            TranslationBackend::DynamicJit,
            TranslationBackend::HybridAot,
            TranslationBackend::QemuUser,
        ] {
            let parsed = TranslationBackend::from_str(backend.as_str()).unwrap();
            assert_eq!(parsed, backend);
            assert_eq!(backend.to_string(), backend.as_str());
        }
        assert!(TranslationBackend::from_str("unknown").is_err());

        let k1 = CacheKeyParams::new("com.example.game", "deadbeef", "arm64-v8a", TranslationBackend::HybridAot)
            .with_translator_version("0.1.0");
        let k2 = CacheKeyParams::new("com.example.game", "deadbeef", "arm64-v8a", TranslationBackend::HybridAot)
            .with_translator_version("0.1.0");
        let k3 = CacheKeyParams::new("com.example.game", "deadbeef", "arm64-v8a", TranslationBackend::DynamicJit)
            .with_translator_version("0.1.0");

        assert_eq!(k1.derive_key().unwrap(), k2.derive_key().unwrap());
        assert_ne!(k1.derive_key().unwrap(), k3.derive_key().unwrap());
    }

    #[test]
    fn put_get_invalidate_and_stats() {
        let tmp = TempDir::new().unwrap();
        let layout = StorageLayout::new(tmp.path().to_path_buf());
        layout.ensure_initialized().unwrap();
        let db = StateDb::open(&layout.state_db_path()).unwrap();
        let store = TranslationCacheStore::new(&db, &layout);

        let key_a = CacheKeyParams::new("com.anr.game1", "aaa111", "arm64-v8a", TranslationBackend::DynamicJit);
        let key_b = CacheKeyParams::new("com.anr.game2", "bbb222", "arm64-v8a", TranslationBackend::HybridAot);

        // Miss before put
        assert!(store.get(&key_a).unwrap().is_none());

        let entry_a = store.put(&key_a, b"translated-jit-bytes").unwrap();
        assert!(entry_a.artifact_path.exists());
        let entry_b = store.put(&key_b, b"translated-aot-bytes-longer").unwrap();
        assert!(entry_b.artifact_path.exists());

        // Hit after put
        let got_a = store.get(&key_a).unwrap().expect("expected cache hit");
        assert_eq!(got_a.payload, b"translated-jit-bytes");

        let st = store.stats().unwrap();
        assert_eq!(st.entry_count, 2);
        assert_eq!(st.hits, 1);
        assert_eq!(st.misses, 1);
        assert_eq!(
            st.total_bytes,
            (b"translated-jit-bytes".len() + b"translated-aot-bytes-longer".len()) as u64
        );

        // Invalidate package 1
        let inv_pkg = store.invalidate_package("com.anr.game1").unwrap();
        assert_eq!(inv_pkg, 1);
        assert!(!entry_a.artifact_path.exists());
        assert!(store.get(&key_a).unwrap().is_none());

        // Invalidate HybridAot backend
        let inv_be = store.invalidate_backend(TranslationBackend::HybridAot).unwrap();
        assert_eq!(inv_be, 1);
        assert!(!entry_b.artifact_path.exists());

        let st_final = store.stats().unwrap();
        assert_eq!(st_final.entry_count, 0);
        assert_eq!(st_final.total_bytes, 0);
    }

    #[test]
    fn missing_disk_artifact_counts_as_miss_and_cleans_row() {
        let tmp = TempDir::new().unwrap();
        let layout = StorageLayout::new(tmp.path().to_path_buf());
        layout.ensure_initialized().unwrap();
        let db = StateDb::open(&layout.state_db_path()).unwrap();
        let store = TranslationCacheStore::new(&db, &layout);

        let key = CacheKeyParams::new("com.anr.stale", "ccc333", "arm64-v8a", TranslationBackend::QemuUser);
        let entry = store.put(&key, b"payload").unwrap();
        fs::remove_file(&entry.artifact_path).unwrap();

        assert!(store.get(&key).unwrap().is_none());
        let st = store.stats().unwrap();
        assert_eq!(st.entry_count, 0);
        assert_eq!(st.misses, 1);
    }

    #[test]
    fn adv_tc_01_corrupted_artifact_and_persistent_stats() {
        let tmp = TempDir::new().unwrap();
        let layout = StorageLayout::new(tmp.path().to_path_buf());
        layout.ensure_initialized().unwrap();
        let db = StateDb::open(&layout.state_db_path()).unwrap();
        let store = TranslationCacheStore::new(&db, &layout);

        let key = CacheKeyParams::new("com.anr.corrupt", "ddd444", "arm64-v8a", TranslationBackend::HybridAot);
        let entry = store.put(&key, b"valid-x86-64-code").unwrap();
        assert!(store.get(&key).unwrap().is_some());

        // Truncate/corrupt on disk
        fs::write(&entry.artifact_path, b"trunc").unwrap();
        assert!(store.get(&key).unwrap().is_none());

        // Stats persist across new TranslationCacheStore instance (TC-02)
        let store2 = TranslationCacheStore::new(&db, &layout);
        let st = store2.stats().unwrap();
        assert_eq!(st.entry_count, 0);
        assert_eq!(st.hits, 1);
        assert_eq!(st.misses, 1);
    }
}
