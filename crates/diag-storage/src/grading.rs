//! Bounded scan statistics and latency grading.
//!
//! Only the verification pass can produce a damaged cell. This module receives
//! latencies of successful reads, including successful but very slow reads.

use diag_model::{CellGrade, DriveMediaKind};
use std::collections::VecDeque;

mod pool;
pub use pool::{SurfaceBucket, worst_case_pool};

const WINDOW: usize = 128;
pub const SAMPLE_CAPACITY: usize = 10_000;

/// Most recent successful normal cells, in milliseconds per MiB.
#[derive(Debug, Clone)]
pub struct SlidingBaseline {
    window: VecDeque<f64>,
}

impl Default for SlidingBaseline {
    fn default() -> Self {
        Self {
            window: VecDeque::with_capacity(WINDOW),
        }
    }
}

impl SlidingBaseline {
    /// Observe a successful cell with grade Excellent, Good or Normal.
    pub fn observe(&mut self, ms_per_mb: f64) {
        if !ms_per_mb.is_finite() || ms_per_mb <= 0.0 {
            return;
        }
        if self.window.len() == WINDOW {
            self.window.pop_front();
        }
        self.window.push_back(ms_per_mb);
    }

    /// Return the rolling P50 without allocating on every scanned cell.
    pub fn median(&self) -> Option<f64> {
        if self.window.is_empty() {
            return None;
        }
        let mut scratch = [0.0; WINDOW];
        let values = &mut scratch[..self.window.len()];
        for (v, sample) in values.iter_mut().zip(&self.window) {
            *v = *sample;
        }
        values.sort_unstable_by(f64::total_cmp);
        Some(percentile(values, 0.5))
    }

    /// Ordered from oldest to newest for replay on resume.
    pub fn samples(&self) -> Vec<f64> {
        self.window.iter().copied().collect()
    }
}

/// Exclusive upper limits for Excellent, Good, Normal and Poor in milliseconds.
pub fn thresholds(kind: DriveMediaKind) -> [f64; 4] {
    match kind {
        DriveMediaKind::Nvme => [5.0, 15.0, 40.0, 150.0],
        DriveMediaKind::SataSsd => [10.0, 25.0, 60.0, 200.0],
        DriveMediaKind::Hdd | DriveMediaKind::Unknown => [30.0, 80.0, 150.0, 400.0],
    }
}

/// Successful reads are at worst Severe. Failed reads require re-verification.
pub fn grade(kind: DriveMediaKind, max_read_ms: f64, baseline: Option<f64>) -> CellGrade {
    use CellGrade::*;
    use DriveMediaKind::*;

    // Treat unknown media conservatively as rotating media. A measured delay
    // never becomes a read error, even at or above 500/600/1000 ms.
    let [good, normal, poor, severe] = thresholds(kind);
    let floor = match kind {
        Nvme | SataSsd => 15.0,
        Hdd | Unknown => 50.0,
    };
    let absolute = if max_read_ms < good {
        Excellent
    } else if max_read_ms < normal {
        Good
    } else if max_read_ms < poor {
        Normal
    } else if max_read_ms < severe {
        Poor
    } else {
        Severe
    };

    let Some(median) = baseline.filter(|m| m.is_finite() && *m > 0.0) else {
        return absolute;
    };
    // Relative gates tolerate ordinary variation and match the P3L slow
    // sample definition (> 3x median). Never lock in a fast TRIM region.
    let ratio = max_read_ms / median;
    let relative = if ratio <= 1.5 {
        Excellent
    } else if ratio <= 2.0 || max_read_ms < good {
        // A fast TRIM region can make the rolling median arbitrarily small.
        // Preserve the absolute healthy range even at an extreme ratio.
        Good
    } else if ratio <= 3.0 || max_read_ms < floor {
        Normal
    } else if ratio <= 8.0 {
        Poor
    } else {
        Severe
    };
    if absolute as u8 > relative as u8 {
        absolute
    } else {
        relative
    }
}

/// P3L uses linear interpolation, population standard deviation, and the
/// fraction of sequential samples strictly greater than three times P50.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct P3LScanStats {
    pub has_scan: bool,
    pub is_nvme: bool,
    pub p50_seq_1mb_ms: Option<f64>,
    pub p95_seq_1mb_ms: Option<f64>,
    pub p50_rnd_4k_ms: Option<f64>,
    pub p95_rnd_4k_ms: Option<f64>,
    pub coefficient_of_variation: Option<f64>,
    pub slow_ratio: f64,
    pub read_failures: u32,
}

/// A deterministic Algorithm R sampler. The stream index is the random
/// generator's counter, so no extra PRNG state is required in a checkpoint.
#[derive(Clone, Debug)]
pub struct Reservoir {
    samples: Vec<f64>,
    seen: u64,
}

impl Default for Reservoir {
    fn default() -> Self {
        Self {
            samples: Vec::with_capacity(SAMPLE_CAPACITY),
            seen: 0,
        }
    }
}

impl Reservoir {
    /// Observe one sequential 1 MiB read.
    pub fn push(&mut self, ms: f64) {
        if !ms.is_finite() || ms < 0.0 || self.seen == u64::MAX {
            return;
        }
        self.seen += 1;
        if self.samples.len() < SAMPLE_CAPACITY {
            self.samples.push(ms);
        } else {
            let idx = draw_index(self.seen);
            if idx < SAMPLE_CAPACITY as u64 {
                self.samples[idx as usize] = ms;
            }
        }
    }

    pub fn samples(&self) -> &[f64] {
        &self.samples
    }

    pub fn seen(&self) -> u64 {
        self.seen
    }

    /// Replay a checkpoint. Reject inconsistent or non-finite samples instead
    /// of importing invalid floating-point state into the grading model.
    pub fn restore(samples: Vec<f64>, seen: u64) -> Self {
        if samples.len() as u64 != seen.min(SAMPLE_CAPACITY as u64)
            || samples.iter().any(|m| !m.is_finite() || *m < 0.0)
        {
            return Self::default();
        }
        let mut reservoir = Self::default();
        reservoir.samples.extend(samples);
        reservoir.seen = seen;
        reservoir
    }

    /// At most 10,000 elements are copied and sorted, even for multi-TB scans.
    pub fn stats(&self, read_failures: u32, is_nvme: bool) -> P3LScanStats {
        let mut stats = P3LScanStats {
            read_failures,
            is_nvme,
            ..Default::default()
        };
        if self.samples.is_empty() {
            return stats;
        }
        let mut sorted = self.samples.clone();
        sorted.sort_unstable_by(f64::total_cmp);
        let n = sorted.len() as f64;
        let p50 = percentile(&sorted, 0.5);
        stats.has_scan = true;
        stats.p50_seq_1mb_ms = Some(p50);
        stats.p95_seq_1mb_ms = Some(percentile(&sorted, 0.95));
        let mean = sorted.iter().sum::<f64>() / n;
        if mean > 0.0 {
            let variance = sorted
                .iter()
                .map(|ms| {
                    let d = ms - mean;
                    d * d
                })
                .sum::<f64>()
                / n;
            stats.coefficient_of_variation = Some(variance.sqrt() / mean);
        }
        stats.slow_ratio = sorted.iter().filter(|&&ms| ms > 3.0 * p50).count() as f64 / n;
        stats
    }
}

// Callers pass non-empty, ascending samples and fractions in [0,1].
fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    let pos = fraction * (sorted.len() - 1) as f64;
    let t = pos.fract();
    sorted[pos.floor() as usize] * (1.0 - t) + sorted[pos.ceil() as usize] * t
}

// SplitMix64, followed by multiply-high range reduction with rejection to
// avoid modulo bias. The input stream counter starts at one.
fn draw_index(n: u64) -> u64 {
    let mut state = n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    loop {
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        let product = u128::from(z ^ (z >> 31)) * u128::from(n);
        let low = product as u64;
        if low >= n || low >= n.wrapping_neg() % n {
            return (product >> 64) as u64;
        }
        state = state.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests;
