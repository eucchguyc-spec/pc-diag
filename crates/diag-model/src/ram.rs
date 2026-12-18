//! Portable RAM diagnostics. Addresses are offsets in the test allocation,
//! not physical addresses, DIMM identifiers or a memory-controller map.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io, path::PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheBypassMode {
    #[default]
    Auto,
    FlushAll,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CpuSchedulingMode {
    #[default]
    AllCores,
    PCoresOnly,
    CustomCount(u32),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RamSuitePreset {
    Quick,
    #[default]
    Standard,
    Extended,
    Custom {
        #[serde(default)]
        enabled_patterns: Vec<RamPatternId>,
    },
}

macro_rules! patterns {
    ($first:ident,$($pattern:ident),+) => {
        #[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Hash,PartialOrd,Ord,Serialize,Deserialize)]
        pub enum RamPatternId { #[default] $first, $($pattern),+ }
        impl RamPatternId {
            pub const ALL:[Self;15]=[Self::$first,$(Self::$pattern),+];
            pub const fn as_str(self)->&'static str {
                match self {Self::$first=>stringify!($first),$(Self::$pattern=>stringify!($pattern)),+}
            }
        }
    }
}
patterns!(
    AddressInAddress,
    WalkingOnesZeros,
    InverseCheckerboard,
    RandomBlockMove,
    Xorshift64Prng,
    RandomSeq64,
    RandomSeq128,
    Modulo20,
    BitFade,
    ByteEnableMask,
    CacheCoherencyContention,
    RandomBankConflict,
    UnalignedStraddling,
    ReadWriteTurnaround,
    RowHammerBestEffort
);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RamTestConfig {
    pub requested_mib: Option<u64>,
    pub suite: RamSuitePreset,
    pub passes: u32,
    pub scheduling: CpuSchedulingMode,
    pub cache_bypass_mode: CacheBypassMode,
    pub try_large_pages: bool,
    pub bit_fade_wait_secs: u64,
    pub enable_row_hammer: bool,
    pub max_error_count: u64,
    pub thermal_warn_c: f32,
    pub checkpoint_path: Option<PathBuf>,
}
impl Default for RamTestConfig {
    fn default() -> Self {
        Self {
            requested_mib: None,
            suite: RamSuitePreset::Standard,
            passes: 3,
            scheduling: CpuSchedulingMode::AllCores,
            cache_bypass_mode: CacheBypassMode::Auto,
            try_large_pages: true,
            bit_fade_wait_secs: 30,
            enable_row_hammer: false,
            max_error_count: 10_000,
            thermal_warn_c: 95.,
            checkpoint_path: None,
        }
    }
}
impl RamTestConfig {
    pub fn patterns(&self) -> Vec<RamPatternId> {
        use RamPatternId::*;
        RamPatternId::ALL
            .into_iter()
            .filter(|pattern| {
                if *pattern == RowHammerBestEffort {
                    return self.enable_row_hammer
                        && match &self.suite {
                            RamSuitePreset::Custom { enabled_patterns } => {
                                enabled_patterns.contains(pattern)
                            }
                            _ => true,
                        };
                }
                match &self.suite {
                    RamSuitePreset::Quick => matches!(
                        pattern,
                        AddressInAddress
                            | WalkingOnesZeros
                            | InverseCheckerboard
                            | ByteEnableMask
                            | UnalignedStraddling
                    ),
                    RamSuitePreset::Standard => {
                        !matches!(pattern, RandomSeq64 | RandomSeq128 | Modulo20 | BitFade)
                    }
                    RamSuitePreset::Extended => true,
                    RamSuitePreset::Custom { enabled_patterns } => {
                        enabled_patterns.contains(pattern)
                    }
                }
            })
            .collect()
    }
    pub fn validate(&self) -> io::Result<()> {
        let fail = |key| io::Error::new(io::ErrorKind::InvalidInput, key);
        if !(1..=999).contains(&self.passes) {
            return Err(fail("RAM:Passes"));
        }
        if self.requested_mib == Some(0) {
            return Err(fail("RAM:MiB"));
        }
        if self.scheduling == CpuSchedulingMode::CustomCount(0) {
            return Err(fail("RAM:Threads"));
        }
        if self.max_error_count == 0 {
            return Err(fail("RAM:MaxErrors"));
        }
        if !self.thermal_warn_c.is_finite() || self.thermal_warn_c <= 0.0 {
            return Err(fail("RAM:Temperature"));
        }
        if let RamSuitePreset::Custom { enabled_patterns } = &self.suite
            && enabled_patterns.contains(&RamPatternId::RowHammerBestEffort)
            && !self.enable_row_hammer
        {
            return Err(fail("RAM:RowHammerOptIn"));
        }
        if self.patterns().is_empty() {
            return Err(fail("RAM:EmptySuite"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorReReadClass {
    TransientOrReadError,
    PersistentOrWriteError,
    UnstableMultipleValues,
    #[default]
    Skipped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RamTestResult {
    Pass,
    Fail,
    AbortedWatchdog,
    #[default]
    Cancelled,
    Running,
}
impl RamTestResult {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::AbortedWatchdog => "ABORTED_WATCHDOG",
            Self::Cancelled => "CANCELLED",
            Self::Running => "RUNNING",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RamErrorSample {
    pub pass: u32,
    pub pattern_id: RamPatternId,
    pub byte_offset: u64,
    pub offset_delta_from_prev: Option<u64>,
    pub expected_hex: String,
    pub actual_hex: String,
    pub reread_hex: Option<String>,
    pub reread_class: ErrorReReadClass,
    pub logical_processor: u32,
    pub processor_group: u16,
    pub l1_self_check_passed: Option<bool>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmbiosMemoryStickInfo {
    pub populated: bool,
    pub device_locator: Option<String>,
    pub capacity_mib: Option<u64>,
    pub configured_speed_mts: Option<u32>,
    pub configured_voltage_mv: Option<u16>,
    pub manufacturer: Option<String>,
    pub part_number: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmbiosMemorySnapshot {
    pub total_capacity_mib: Option<u64>,
    pub slot_count: u32,
    pub sticks: Vec<SmbiosMemoryStickInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThermalWarningEvent {
    pub timestamp_utc: DateTime<Utc>,
    pub sensor_name: String,
    pub temp_c: f32,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PatternStat {
    pub pattern_id: RamPatternId,
    pub errors: u64,
    pub bandwidth_gbps: f64,
    pub duration_secs: f64,
    pub flush_secs: f64,
    pub note: String,
    pub bytes_processed: u64,
    pub runs: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RamTestReport {
    pub config: RamTestConfig,
    pub result: RamTestResult,
    pub started_at_utc: DateTime<Utc>,
    pub ended_at_utc: Option<DateTime<Utc>>,
    pub allocated_mib: u64,
    pub allocation_mode: String,
    pub virtual_locked_mib: u64,
    pub threads_used: u32,
    pub scheduling_used: CpuSchedulingMode,
    pub core_types: Vec<String>,
    pub cache_bypass_used: CacheBypassMode,
    pub cache_line_size_bytes: u32,
    pub write_primitive_used: String,
    pub flush_primitive_used: String,
    pub total_flush_secs: f64,
    pub passes_completed: u32,
    pub patterns_completed: u64,
    pub smbios_snapshot: Option<SmbiosMemorySnapshot>,
    pub total_errors: u64,
    pub bits_in_error_mask_hex: String,
    pub flip_0_to_1_count: u64,
    pub flip_1_to_0_count: u64,
    pub byte_lane_error_counts: [u64; 8],
    #[serde(with = "bits")]
    pub bit_error_counts: [u64; 64],
    pub l1_self_check_failures: u64,
    pub whea19_delta_count: Option<u64>,
    pub suspected_cpu_or_imc_flag: bool,
    pub per_pattern_stats: Vec<PatternStat>,
    pub thermal_warnings: Vec<ThermalWarningEvent>,
    pub latest_temperatures: BTreeMap<String, f32>,
    pub watchdog_events: Vec<String>,
    pub error_samples: Vec<RamErrorSample>,
    pub warnings: Vec<String>,
}

impl Default for RamTestReport {
    fn default() -> Self {
        Self {
            config: Default::default(),
            result: Default::default(),
            started_at_utc: DateTime::UNIX_EPOCH,
            ended_at_utc: None,
            allocated_mib: 0,
            allocation_mode: String::new(),
            virtual_locked_mib: 0,
            threads_used: 0,
            scheduling_used: Default::default(),
            core_types: vec![],
            cache_bypass_used: CacheBypassMode::Off,
            cache_line_size_bytes: 0,
            write_primitive_used: String::new(),
            flush_primitive_used: String::new(),
            total_flush_secs: 0.,
            passes_completed: 0,
            patterns_completed: 0,
            smbios_snapshot: None,
            total_errors: 0,
            bits_in_error_mask_hex: "0x0000000000000000".into(),
            flip_0_to_1_count: 0,
            flip_1_to_0_count: 0,
            byte_lane_error_counts: [0; 8],
            bit_error_counts: [0; 64],
            l1_self_check_failures: 0,
            whea19_delta_count: None,
            suspected_cpu_or_imc_flag: false,
            per_pattern_stats: vec![],
            thermal_warnings: vec![],
            latest_temperatures: BTreeMap::new(),
            watchdog_events: vec![],
            error_samples: vec![],
            warnings: vec![],
        }
    }
}
mod bits {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
    pub fn serialize<S: Serializer>(v: &[u64; 64], s: S) -> Result<S::Ok, S::Error> {
        v.as_slice().serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u64; 64], D::Error> {
        let v = Vec::<u64>::deserialize(d)?;
        v.try_into()
            .map_err(|_| D::Error::custom("expected 64 memory bit counters"))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RamProgress {
    pub report: RamTestReport,
    pub pass: u32,
    pub pattern_id: RamPatternId,
    pub pattern_index: u32,
    pub pattern_count: u32,
    pub fraction: f32,
    pub phase: String,
    pub elapsed_secs: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportedMemtest86Report {
    pub source_filename: String,
    pub imported_at_utc: DateTime<Utc>,
    pub tool_version: Option<String>,
    pub edition: Option<String>,
    pub result_status: Option<String>,
    pub passes_completed: Option<u32>,
    pub total_errors: Option<u64>,
    pub ecc_corrected: Option<u64>,
    pub ecc_uncorrected: Option<u64>,
    pub bits_in_error_mask_hex: Option<String>,
    pub lowest_error_addr: Option<String>,
    pub highest_error_addr: Option<String>,
    pub per_test_errors: BTreeMap<String, u64>,
    pub failing_dimms: Vec<String>,
    pub recent_error_samples: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presets_are_distinct_and_hammer_requires_explicit_consent() {
        for (suite, n) in [
            (RamSuitePreset::Quick, 5),
            (RamSuitePreset::Standard, 10),
            (RamSuitePreset::Extended, 14),
        ] {
            let mut cfg = RamTestConfig {
                suite,
                ..Default::default()
            };
            let names = cfg.patterns();
            assert_eq!(names.len(), n);
            assert!(!names.contains(&RamPatternId::RowHammerBestEffort));
            cfg.enable_row_hammer = true;
            assert_eq!(cfg.patterns().len(), n + 1);
        }
    }
    #[test]
    fn legacy_snapshot_and_partial_report_preserve_unknowns() {
        let mut snap:crate::SystemSnapshot=serde_json::from_str(r#"{"schema_version":1,"lookback_days":1,"captured_at_utc":"2025-01-01T00:00:00Z","events":null}"#).unwrap();
        assert!(snap.ram_test_report.is_none() && snap.imported_memtest86.is_none());
        let mut r: RamTestReport = serde_json::from_str("{}").unwrap();
        r.bit_error_counts[63] = 42;
        snap.ram_test_report = Some(r);
        snap.imported_memtest86 = Some(Default::default());
        let b = serde_json::to_vec(&snap).unwrap();
        assert_eq!(
            serde_json::from_slice::<crate::SystemSnapshot>(&b).unwrap(),
            snap
        );
    }
}
