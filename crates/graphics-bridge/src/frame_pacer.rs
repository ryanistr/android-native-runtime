use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Aggregate frame-pacing statistics computed from collected frame durations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameMetrics {
    pub sample_count: usize,
    pub avg_frame_time_ms: f64,
    pub avg_fps: f64,
    pub one_percent_low_fps: f64,
    pub p99_frame_time_ms: f64,
    pub min_frame_time_ms: f64,
    pub max_frame_time_ms: f64,
}

/// Collects frame-time samples and computes FPS, 1% low FPS, and p99 frame time.
#[derive(Debug, Clone, Default)]
pub struct FrameSampleCollector {
    samples_ms: Vec<f64>,
}

impl FrameSampleCollector {
    pub fn new() -> Self {
        Self {
            samples_ms: Vec::new(),
        }
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            samples_ms: Vec::with_capacity(cap),
        }
    }

    pub fn record_duration(&mut self, duration: Duration) {
        let ms = duration.as_secs_f64() * 1000.0;
        self.record_ms(ms);
    }

    pub fn record_ms(&mut self, frame_time_ms: f64) {
        if frame_time_ms.is_finite() && frame_time_ms > 0.0 {
            self.samples_ms.push(frame_time_ms);
        }
    }

    pub fn len(&self) -> usize {
        self.samples_ms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples_ms.is_empty()
    }

    pub fn clear(&mut self) {
        self.samples_ms.clear();
    }

    pub fn compute_metrics(&self) -> Option<FrameMetrics> {
        if self.samples_ms.is_empty() {
            return None;
        }
        let mut sorted = self.samples_ms.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));

        let n = sorted.len();
        let sum: f64 = sorted.iter().sum();
        let avg_frame_time_ms = sum / (n as f64);
        let avg_fps = 1000.0 / avg_frame_time_ms;

        // p99 index (nearest-rank)
        let p99_idx = ((0.99 * (n as f64)).ceil() as usize)
            .saturating_sub(1)
            .min(n - 1);
        let p99_frame_time_ms = sorted[p99_idx];

        // 1% low FPS = average FPS of the slowest 1% of frames (at least 1 frame)
        let slow_count = ((n as f64) * 0.01).ceil().max(1.0) as usize;
        let slow_slice = &sorted[n - slow_count..];
        let slow_avg_ms: f64 = slow_slice.iter().sum::<f64>() / (slow_slice.len() as f64);
        let one_percent_low_fps = 1000.0 / slow_avg_ms;

        Some(FrameMetrics {
            sample_count: n,
            avg_frame_time_ms,
            avg_fps,
            one_percent_low_fps,
            p99_frame_time_ms,
            min_frame_time_ms: sorted[0],
            max_frame_time_ms: sorted[n - 1],
        })
    }
}

/// Alias matching `FrameSampleCollector` for callers expecting `FramePacer`.
pub type FramePacer = FrameSampleCollector;
