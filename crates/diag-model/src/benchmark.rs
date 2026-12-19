//! Portable drive benchmark contracts. Sizes are binary, rates decimal.
use crate::{DiagnosticTag, DriveMediaKind, PcieLinkInfo};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BenchMode {
    ReadWrite,
    #[default]
    ReadOnlyRaw,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BenchDataPattern {
    #[default]
    RandomIncompressible,
    ZeroFill,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BenchPreset {
    #[default]
    DefaultCdm8,
    RealWorld,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub enum BenchProfileKind {
    #[default]
    Seq1MQ8T1,
    Seq128KQ32T1,
    Rnd4KQ32T16,
    Rnd4KQ1T1,
    Seq1MQ1T1,
}

impl BenchPreset {
    pub const fn profiles(self) -> &'static [BenchProfileKind] {
        use BenchProfileKind::*;
        match self {
            Self::DefaultCdm8 => &[Seq1MQ8T1, Seq128KQ32T1, Rnd4KQ32T16, Rnd4KQ1T1],
            Self::RealWorld => &[Seq1MQ1T1, Rnd4KQ1T1],
        }
    }
}

impl BenchProfileKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Seq1MQ8T1 => "SEQ1M Q8T1",
            Self::Seq128KQ32T1 => "SEQ128K Q32T1",
            Self::Rnd4KQ32T16 => "RND4K Q32T16",
            Self::Rnd4KQ1T1 => "RND4K Q1T1",
            Self::Seq1MQ1T1 => "SEQ1M Q1T1",
        }
    }
    pub const fn block_bytes(self) -> u32 {
        match self {
            Self::Seq1MQ8T1 | Self::Seq1MQ1T1 => 1 << 20,
            Self::Seq128KQ32T1 => 128 << 10,
            Self::Rnd4KQ32T16 | Self::Rnd4KQ1T1 => 4096,
        }
    }
    pub const fn queue_depth(self) -> u32 {
        match self {
            Self::Seq1MQ8T1 => 8,
            Self::Seq128KQ32T1 | Self::Rnd4KQ32T16 => 32,
            Self::Rnd4KQ1T1 | Self::Seq1MQ1T1 => 1,
        }
    }
    pub const fn threads(self) -> u32 {
        if matches!(self, Self::Rnd4KQ32T16) {
            16
        } else {
            1
        }
    }
    pub const fn is_random(self) -> bool {
        matches!(self, Self::Rnd4KQ32T16 | Self::Rnd4KQ1T1)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BenchConfig {
    pub drive_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_root: Option<String>,
    pub mode: BenchMode,
    pub data_pattern: BenchDataPattern,
    pub preset: BenchPreset,
    pub test_size_mib: u32,
    pub passes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub single_profile: Option<BenchProfileKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_limit_c: Option<i32>,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            drive_index: 0,
            volume_root: None,
            mode: BenchMode::ReadOnlyRaw,
            data_pattern: BenchDataPattern::default(),
            preset: BenchPreset::default(),
            test_size_mib: 1024,
            passes: 5,
            single_profile: None,
            temp_limit_c: None,
        }
    }
}

impl BenchConfig {
    /// Space left free in addition to the single prefilled benchmark file.
    pub const WRITE_RESERVE_BYTES: u64 = 512 << 20;

    pub fn required_free_bytes(&self) -> u64 {
        match self.mode {
            BenchMode::ReadOnlyRaw => 0,
            BenchMode::ReadWrite => self.size_bytes() + Self::WRITE_RESERVE_BYTES,
        }
    }

    pub fn profiles(&self) -> Vec<BenchProfileKind> {
        match self.single_profile {
            Some(kind) => vec![kind],
            None => self.preset.profiles().to_vec(),
        }
    }
    pub fn size_bytes(&self) -> u64 {
        u64::from(self.test_size_mib) << 20
    }
    pub fn validate(&self) -> io::Result<()> {
        let invalid = |s: &'static str| io::Error::new(io::ErrorKind::InvalidInput, s);
        if !matches!(self.test_size_mib, 256 | 1024 | 4096 | 8192) {
            return Err(invalid("Bench:SizeMiB (256, 1024, 4096, 8192)"));
        }
        if !matches!(self.passes, 1 | 3 | 5) {
            return Err(invalid("Bench:Passes (1, 3, 5)"));
        }
        if self
            .single_profile
            .is_some_and(|p| !self.preset.profiles().contains(&p))
        {
            return Err(invalid("Bench:ProfileNotInPreset"));
        }
        if self.temp_limit_c.is_some_and(|v| !(1..=125).contains(&v)) {
            return Err(invalid("Bench:TemperatureLimit"));
        }
        if self.mode == BenchMode::ReadWrite
            && self
                .volume_root
                .as_deref()
                .is_none_or(|s| s.trim().is_empty() || s.contains('\0'))
        {
            return Err(invalid("Bench:VolumeRequired"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BenchMetric {
    pub mb_per_sec: f64,
    pub iops: f64,
    pub latency_avg_us: f64,
    pub latency_p99_us: f64,
    pub bytes_transferred: u64,
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BenchProfileResult {
    pub profile: BenchProfileKind,
    pub actual_threads: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<BenchMetric>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write: Option<BenchMetric>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DriveBenchmarkReport {
    pub config: BenchConfig,
    pub completed_at_utc: DateTime<Utc>,
    pub drive_model: String,
    pub drive_serial: String,
    pub media_kind: DriveMediaKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pcie_link: Option<PcieLinkInfo>,
    pub profiles: Vec<BenchProfileResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_temp_c: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_temp_c: Option<i32>,
    pub thermal_paused_count: u32,
    pub tags: Vec<DiagnosticTag>,
}

/// Volatile information only. Progress never replaces a completed measurement.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BenchProgress {
    pub drive_index: u32,
    /// None while preparing the temporary file.
    pub profile: Option<BenchProfileKind>,
    pub writing: bool,
    pub pass: u32,
    pub passes: u32,
    pub progress_pct: f64,
    pub mb_per_sec: f64,
    pub temperature_c: Option<i32>,
    pub start_temp_c: Option<i32>,
    pub peak_temp_c: Option<i32>,
    pub cooling: bool,
    pub thermal_paused_count: u32,
    pub completed: Vec<BenchProfileResult>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DriveVolume {
    pub root: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
}
