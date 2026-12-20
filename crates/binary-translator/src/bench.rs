use crate::elf::build_minimal_elf64_aarch64;
use crate::translator::{HybridTranslator, TranslatorConfig};
use application_storage::db::StateDb;
use application_storage::layout::StorageLayout;
use chrono::Utc;
use graphics_bridge::FrameSampleCollector;
use input_bridge::FpsLimiter;
use serde::{Deserialize, Serialize};
use std::fs;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use translation_cache::{TranslationBackend, TranslationCacheStore};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostMetadata {
    pub arch: String,
    pub cpu_model: String,
    pub kernel_version: String,
    pub active_profile: String,
    pub timestamp: String,
}

impl HostMetadata {
    pub fn collect(active_profile: impl Into<String>) -> Self {
        let arch = std::env::consts::ARCH.to_string();
        let cpu_model = fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("model name"))
                    .and_then(|l| l.split(':').nth(1))
                    .map(|v| v.trim().to_string())
            })
            .unwrap_or_else(|| "unknown".to_string());
        let kernel_version = fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unknown".to_string());

        Self {
            arch,
            cpu_model,
            kernel_version,
            active_profile: active_profile.into(),
            timestamp: Utc::now().to_rfc3339(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkReport {
    pub host: HostMetadata,
    pub cold_jit_ms: f64,
    pub warm_cache_ms: f64,
    pub aot_translate_ms: f64,
    pub cache_speedup_x: f64,
    pub frame_pacing_avg_fps: f64,
    pub frame_pacing_p99_ms: f64,
    pub storage_init_ms: f64,
}

impl BenchmarkReport {
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn to_markdown(&self) -> String {
        format!(
            "# ANR Benchmark Report\n\n\
             - **Timestamp**: {}\n\
             - **Architecture**: {}\n\
             - **CPU Model**: {}\n\
             - **Kernel**: {}\n\
             - **Active Profile**: {}\n\n\
             | Metric | Value |\n\
             |---|---|\n\
             | Cold JIT Translation | {:.3} ms |\n\
             | Warm Cache Load | {:.3} ms |\n\
             | AOT Translation | {:.3} ms |\n\
             | Cache Hit/Miss Speedup | {:.2}x |\n\
             | Frame Pacing Avg FPS | {:.2} FPS |\n\
             | Frame Pacing p99 | {:.3} ms |\n\
             | Storage/DB Init | {:.3} ms |\n",
            self.host.timestamp,
            self.host.arch,
            self.host.cpu_model,
            self.host.kernel_version,
            self.host.active_profile,
            self.cold_jit_ms,
            self.warm_cache_ms,
            self.aot_translate_ms,
            self.cache_speedup_x,
            self.frame_pacing_avg_fps,
            self.frame_pacing_p99_ms,
            self.storage_init_ms,
        )
    }
}

/// Run a deterministic benchmark suite covering cold JIT, warm cache load, AOT translation,
/// frame-pacing accuracy, and storage initialization (`F-45`).
pub fn run_deterministic_benchmarks(active_profile: &str) -> Result<BenchmarkReport, String> {
    let host = HostMetadata::collect(active_profile);

    // Build a synthetic 256-instruction AArch64 ELF64 binary (MOVZ + ADD + NOPs + RET)
    let mut code = Vec::with_capacity(256 * 4);
    code.extend_from_slice(&0xD280_0540u32.to_le_bytes()); // MOVZ X0, #42
    for _ in 0..254 {
        code.extend_from_slice(&0x9100_0400u32.to_le_bytes()); // ADD X0, X0, #1
    }
    code.extend_from_slice(&0xD65F_03C0u32.to_le_bytes()); // RET
    let elf = build_minimal_elf64_aarch64(0x40_0000, &code);

    let tmp = TempDir::new().map_err(|e| e.to_string())?;
    let t_storage = Instant::now();
    let layout = StorageLayout::new(tmp.path().to_path_buf());
    layout.ensure_initialized().map_err(|e| e.to_string())?;
    let db = StateDb::open(&layout.state_db_path()).map_err(|e| e.to_string())?;
    let storage_init_ms = t_storage.elapsed().as_secs_f64() * 1000.0;

    let cache = TranslationCacheStore::new(&db, &layout);

    let jit = HybridTranslator::new(TranslatorConfig {
        backend: TranslationBackend::DynamicJit,
        ..Default::default()
    })
    .map_err(|e| e.to_string())?;

    let t_cold = Instant::now();
    let cold_out = jit
        .translate_elf("com.anr.bench", &elf, &cache)
        .map_err(|e| e.to_string())?;
    let cold_jit_ms = t_cold.elapsed().as_secs_f64() * 1000.0;
    if cold_out.cache_hit {
        return Err("expected cold miss on initial benchmark translation".to_string());
    }

    let t_warm = Instant::now();
    let warm_out = jit
        .translate_elf("com.anr.bench", &elf, &cache)
        .map_err(|e| e.to_string())?;
    let warm_cache_ms = t_warm.elapsed().as_secs_f64() * 1000.0;
    if !warm_out.cache_hit {
        return Err("expected warm cache hit on second benchmark translation".to_string());
    }

    let aot = HybridTranslator::new(TranslatorConfig {
        backend: TranslationBackend::HybridAot,
        ..Default::default()
    })
    .map_err(|e| e.to_string())?;
    let t_aot = Instant::now();
    let _aot_out = aot
        .translate_elf("com.anr.bench", &elf, &cache)
        .map_err(|e| e.to_string())?;
    let aot_translate_ms = t_aot.elapsed().as_secs_f64() * 1000.0;

    let cache_speedup_x = if warm_cache_ms > 0.0 {
        cold_jit_ms / warm_cache_ms
    } else {
        1.0
    };

    // Frame-pacing accuracy check using FpsLimiter(60) + FrameSampleCollector
    let limiter = FpsLimiter::new(60).map_err(|e| e.to_string())?;
    let mut collector = FrameSampleCollector::new();
    for i in 0..60u64 {
        let work = Duration::from_micros(4000 + (i % 5) * 200);
        let sleep = limiter.sleep_duration_for_elapsed(work);
        collector.record_duration(work + sleep);
    }
    let metrics = collector
        .compute_metrics()
        .ok_or_else(|| "missing frame metrics".to_string())?;

    Ok(BenchmarkReport {
        host,
        cold_jit_ms,
        warm_cache_ms,
        aot_translate_ms,
        cache_speedup_x,
        frame_pacing_avg_fps: metrics.avg_fps,
        frame_pacing_p99_ms: metrics.p99_frame_time_ms,
        storage_init_ms,
    })
}
