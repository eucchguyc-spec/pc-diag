//! Logical indices and affinity bits are local to each processor group.
//! The position in apic_ids corresponds to the same position in logical_processor_ids.
//! u32::MAX means that CPUID identity could not be confirmed.
use crate::DiagnosticTag;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Eq)]
#[serde(default)]
pub struct PhysicalCoreInfo {
    pub core_index: usize,
    pub is_p_core: bool,
    pub is_favored: bool,
    pub scheduling_class: u8,
    pub efficiency_class: u8,
    pub logical_processor_ids: Vec<u32>,
    pub apic_ids: Vec<u32>,
    pub group: u16,
    pub affinity_mask: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Eq)]
#[serde(default)]
pub struct CpuTopologyMap {
    pub processor_name: String,
    pub cpuid_signature: String,
    pub p_core_count: usize,
    pub e_core_count: usize,
    pub logical_count: usize,
    pub cores: Vec<PhysicalCoreInfo>,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum MicrocodeRiskLevel {
    Mitigated,
    HighRiskPre0x129,
    NotApplicable,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Eq)]
#[serde(default)]
pub struct MicrocodeAssessment {
    pub revision_hex: String,
    pub risk_level: MicrocodeRiskLevel,
    pub spec_note: String,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum CoreSelectionPreset {
    FavoredPCoresOnly,
    #[default]
    AllPCores,
    AllECores,
    AllMixed,
    CustomCores,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreadAllocation {
    CoreRatio {
        pct: u8,
        min_cores: u32,
        max_cores: u32,
    },
    FixedThreads(u32),
}
impl Default for ThreadAllocation {
    fn default() -> Self {
        Self::FixedThreads(1)
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum WorkloadKind {
    #[default]
    PerCoreBoostSweep,
    ShaderWarmup,
    ArchiveDecompression,
    ParallelBuild,
    HybridVideoEncode,
    JitTlsBurst,
    WindowsSetupSimulation,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Eq)]
#[serde(default)]
pub struct WorkloadStageConfig {
    pub kind: WorkloadKind,
    pub enabled: bool,
    pub duration_secs: u32,
    pub thread_allocation: ThreadAllocation,
    pub allow_smt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pulse_active_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pulse_idle_ms: Option<u64>,
    pub pulse_jitter: bool,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum DegradationPreset {
    #[default]
    Quick,
    Standard,
    Deep,
    Custom,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum FailurePolicy {
    #[default]
    StopOnFirstError,
    CompletePassAndMapCores,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Eq)]
#[serde(default)]
pub struct CpuDegradationConfig {
    pub preset: DegradationPreset,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loops: Option<u32>,
    pub core_selection: CoreSelectionPreset,
    pub selected_core_indices: Vec<usize>,
    pub stages: Vec<WorkloadStageConfig>,
    pub failure_policy: FailurePolicy,
    pub pkg_temp_limit_c: i32,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum CoreHealthVerdict {
    Pass,
    Fail,
    Skipped,
    #[default]
    Untested,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CoreDegradationResult {
    pub core_index: usize,
    pub is_p_core: bool,
    pub is_favored: bool,
    pub apic_ids: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_freq_mhz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_perf_pct: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_ratio: Option<f32>,
    pub thermal_throttled: bool,
    pub verified_blocks: u64,
    pub checksum_errors: u64,
    pub whea_19_count: u64,
    pub whea_18_count: u64,
    pub exceptions_caught: u64,
    pub verdict: CoreHealthVerdict,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DegradationAnomaly {
    pub elapsed_ms: u64,
    pub timestamp_utc: DateTime<Utc>,
    pub loop_index: u32,
    pub workload: WorkloadKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_core: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apic_id: Option<u32>,
    pub kind: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_record_id: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CpuDegradationReport {
    pub config: CpuDegradationConfig,
    pub topology: CpuTopologyMap,
    pub microcode: MicrocodeAssessment,
    pub started_at_utc: DateTime<Utc>,
    pub ended_at_utc: DateTime<Utc>,
    pub actual_duration_secs: f64,
    pub completed_loops: u32,
    pub overall_passed: bool,
    pub stop_reason: String,
    pub core_results: Vec<CoreDegradationResult>,
    pub anomalies: Vec<DegradationAnomaly>,
    pub tags: Vec<DiagnosticTag>,
    pub whea_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_pkg_temp_c: Option<f32>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CpuDiagTelemetry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pkg_temp_c: Option<f32>,
    pub cores: Vec<CpuDiagCoreSample>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CpuDiagCoreSample {
    pub core_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freq_mhz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perf_pct: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<f32>,
    pub thermal_throttled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CpuDegradationProgress {
    pub report: CpuDegradationReport,
    pub elapsed_ms: u64,
    pub loop_index: u32,
    pub workload: WorkloadKind,
    pub active_cores: Vec<usize>,
    pub stage_elapsed_ms: u64,
    pub stage_total_secs: u32,
    pub estimated_total_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_temp_c: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Eq, Copy)]
#[serde(default)]
pub struct CpuAffinity {
    pub core_index: usize,
    pub group: u16,
    pub logical: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apic_id: Option<u32>,
}

impl WorkloadKind {
    pub const ALL: [Self; 7] = [
        Self::PerCoreBoostSweep,
        Self::ShaderWarmup,
        Self::ArchiveDecompression,
        Self::ParallelBuild,
        Self::HybridVideoEncode,
        Self::JitTlsBurst,
        Self::WindowsSetupSimulation,
    ];
    pub const fn label(self) -> &'static str {
        match self {
            Self::PerCoreBoostSweep => "Boost sweep",
            Self::ShaderWarmup => "Shader warmup",
            Self::ArchiveDecompression => "Archive decompression",
            Self::ParallelBuild => "Parallel build",
            Self::HybridVideoEncode => "Hybrid video encode",
            Self::JitTlsBurst => "JIT / TLS burst",
            Self::WindowsSetupSimulation => "WindowsSetupSimulation",
        }
    }
}

impl DegradationPreset {
    pub fn to_config(self) -> CpuDegradationConfig {
        use ThreadAllocation::*;
        let (loops, per_core) = match self {
            Self::Quick => (2, 8),
            Self::Standard => (4, 15),
            Self::Deep => (8, 25),
            Self::Custom => (1, 8),
        };
        let mut stages = Vec::new();
        for kind in WorkloadKind::ALL {
            use WorkloadKind::*;
            let (seconds, pct, lo, hi) = match kind {
                PerCoreBoostSweep => (per_core, 0, 1, 1),
                ShaderWarmup => (25, 50, 2, 6),
                ArchiveDecompression => (20, 75, 3, 8),
                ParallelBuild => (20, 100, 1, 32),
                HybridVideoEncode => (20, 50, 2, 4),
                JitTlsBurst => (15, 25, 1, 2),
                WindowsSetupSimulation => (25, 50, 2, 4),
            };
            let pulse = match kind {
                JitTlsBurst => Some((25, 10)),
                WindowsSetupSimulation => Some((35, 3)),
                _ => None,
            };
            stages.push(WorkloadStageConfig {
                kind,
                enabled: true,
                duration_secs: seconds,
                thread_allocation: if pct == 0 {
                    FixedThreads(1)
                } else {
                    CoreRatio {
                        pct,
                        min_cores: lo,
                        max_cores: hi,
                    }
                },
                allow_smt: false,
                pulse_active_ms: pulse.map(|p| p.0),
                pulse_idle_ms: pulse.map(|p| p.1),
                pulse_jitter: pulse.is_some(),
            });
        }
        CpuDegradationConfig {
            preset: self,
            loops: Some(loops),
            core_selection: CoreSelectionPreset::AllPCores,
            selected_core_indices: vec![],
            stages,
            failure_policy: FailurePolicy::StopOnFirstError,
            pkg_temp_limit_c: 100,
        }
    }
}
impl Default for CpuDegradationConfig {
    fn default() -> Self {
        DegradationPreset::Quick.to_config()
    }
}

impl WorkloadStageConfig {
    pub fn runnable(&self) -> bool {
        self.enabled && self.duration_secs > 0
    }
    pub fn thread_count(&self, physical: usize, logical: usize) -> usize {
        if !self.runnable() || physical == 0 {
            return 0;
        }
        if self.kind == WorkloadKind::PerCoreBoostSweep {
            return 1;
        }
        let cap = if self.allow_smt { logical } else { physical };
        match self.thread_allocation {
            ThreadAllocation::FixedThreads(n) => (n as usize).min(cap),
            ThreadAllocation::CoreRatio {
                pct,
                min_cores,
                max_cores,
            } => physical
                .saturating_mul(usize::from(pct))
                .div_ceil(100)
                .max(min_cores as usize)
                .min(max_cores as usize)
                .min(cap),
        }
    }
}
impl CpuDegradationConfig {
    pub fn validate(&self) -> io::Result<()> {
        let invalid = |s| io::Error::new(io::ErrorKind::InvalidInput, s);
        if self.loops.is_some_and(|n| !(1..=50).contains(&n)) {
            return Err(invalid("CpuDiag:Loops"));
        }
        if !(1..=100).contains(&self.pkg_temp_limit_c) {
            return Err(invalid("CpuDiag:TemperatureLimit"));
        }
        if self.core_selection == CoreSelectionPreset::CustomCores
            && self.selected_core_indices.is_empty()
        {
            return Err(invalid("CpuDiag:NoSelectedCores"));
        }
        if !self.stages.iter().any(WorkloadStageConfig::runnable) {
            return Err(invalid("CpuDiag:NoWorkloads"));
        }
        let mut kinds = std::collections::BTreeSet::new();
        for s in self.stages.iter().filter(|s| s.runnable()) {
            if !kinds.insert(s.kind) {
                return Err(invalid("CpuDiag:DuplicateWorkload"));
            }
            if matches!(s.thread_allocation, ThreadAllocation::FixedThreads(0))
                || matches!(s.thread_allocation,ThreadAllocation::CoreRatio{pct,min_cores,max_cores} if !(1..=100).contains(&pct)||min_cores==0||max_cores<min_cores)
            {
                return Err(invalid("CpuDiag:ThreadAllocation"));
            }
            if s.duration_secs > 86400
                || s.pulse_active_ms.is_some_and(|n| !(1..=60000).contains(&n))
                || s.pulse_idle_ms.is_some_and(|n| n > 60000)
            {
                return Err(invalid("CpuDiag:Duration"));
            }
        }
        Ok(())
    }
    pub fn selected<'a>(&self, map: &'a CpuTopologyMap) -> Vec<&'a PhysicalCoreInfo> {
        use CoreSelectionPreset::*;
        let mut result: Vec<_> = map
            .cores
            .iter()
            .filter(|core| match self.core_selection {
                FavoredPCoresOnly => core.is_p_core && core.is_favored,
                AllPCores => core.is_p_core,
                AllECores => !core.is_p_core,
                AllMixed => true,
                CustomCores => self.selected_core_indices.contains(&core.core_index),
            })
            .collect();
        result.sort_by_key(|c| {
            (
                !c.is_favored,
                std::cmp::Reverse(c.scheduling_class),
                if self.core_selection == CustomCores {
                    self.selected_core_indices
                        .iter()
                        .position(|v| *v == c.core_index)
                        .unwrap_or(usize::MAX)
                } else {
                    c.core_index
                },
            )
        });
        result
    }
    pub fn estimate_secs(&self, map: &CpuTopologyMap) -> u64 {
        let n = self.selected(map).len() as u64;
        if n == 0 {
            return 0;
        }
        self.stages
            .iter()
            .filter(|s| s.runnable())
            .fold(0u64, |total, s| {
                let scale = if s.kind == WorkloadKind::PerCoreBoostSweep {
                    n
                } else {
                    1
                };
                total.saturating_add(scale.saturating_mul(s.duration_secs.into()))
            })
            .saturating_mul(self.loops.unwrap_or(0).into())
    }
}

/// A sweep returns the serial list of one-worker assignments. Other stages
/// take distinct cores before consuming any explicitly allowed SMT siblings.
pub fn resolve_stage_affinities(
    map: &CpuTopologyMap,
    config: &CpuDegradationConfig,
    stage: &WorkloadStageConfig,
) -> Vec<CpuAffinity> {
    let cores = config.selected(map);
    if !stage.runnable() {
        return vec![];
    }
    let n = if stage.kind == WorkloadKind::PerCoreBoostSweep {
        cores.len()
    } else {
        stage.thread_count(
            cores.len(),
            cores.iter().map(|c| c.logical_processor_ids.len()).sum(),
        )
    };
    let siblings = if stage.allow_smt && stage.kind != WorkloadKind::PerCoreBoostSweep {
        64
    } else {
        1
    };
    let mut slots = Vec::with_capacity(n);
    for k in 0..siblings {
        for core in &cores {
            if slots.len() == n {
                return slots;
            }
            if let Some(&logical) = core.logical_processor_ids.get(k)
                && logical < usize::BITS
                && core.affinity_mask & (1usize << logical) != 0
            {
                slots.push(CpuAffinity {
                    core_index: core.core_index,
                    group: core.group,
                    logical,
                    apic_id: core.apic_ids.get(k).copied().filter(|id| *id != u32::MAX),
                });
            }
        }
    }
    slots
}
