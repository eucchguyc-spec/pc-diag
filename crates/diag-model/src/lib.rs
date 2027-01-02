//! Portable data contracts for diagnostic snapshots and their differences.
//! All timestamps are UTC and incident identifiers persist across captures.

#![forbid(unsafe_code)]

mod ai_gpu;
pub use ai_gpu::*;
mod benchmark;
mod rma_clone;
pub use rma_clone::*;
mod completion;
pub use completion::*;
mod cpu_degradation;
mod devices;
pub use cpu_degradation::*;
pub use devices::*;
mod kernel_sensors;
mod sensor_tree;
pub use kernel_sensors::*;
pub use sensor_tree::*;
pub mod code_catalog;
pub use benchmark::*;
mod native_jump;
pub use native_jump::NativeJumpTarget;
mod readiness_guide;
pub use readiness_guide::ReadinessGuide;
mod valorant;
pub use valorant::{ValorantLaunchObservation, ValorantRuntimeEvidence, VanguardCondition};
mod hvci;
pub use hvci::*;
mod timeline;
pub use timeline::*;
mod ram;
mod session;
pub use ram::*;
mod update;
pub use update::*;
mod known_errors;
pub use known_errors::*;
mod ping;
mod storage;
mod wireless;
pub use ping::*;
pub use session::*;
pub use storage::*;
pub use wireless::*;
mod hardware;
pub use hardware::*;
mod hardware_diff;
pub use hardware_diff::HardwareChange;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
pub enum Severity {
    #[default]
    Info,
    Warn,
    Fail,
}

/// Labels may coexist on a single incident.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DiagnosticTag {
    OutdatedCpuMicrocode,
    CpuComputationError,
    CpuThermalLimit,
    SuddenPowerLoss,
    ForcedPowerOff,
    PowerDropGpuTimeout,
    Bsod,
    GpuTdr,
    WheaHardwareError,
    StorageResetError,
    InterfaceLink,
    MediaHealth,
    OutputOnIgpu,
    RefreshRateMismatch,
    ThermalDeltaHigh,
    FanStall,
    VramSpillover,
    ThrottleActive,
    SingleChannel,
    DimmMismatch,
    RamBaseClock,
    DeviceProblemCode,
    UsbErrorOrDisconnect,
    MissingDeviceDriver,
    UsbPnpChurn,
    DpcSpike,
    StorageReadStall,
    SilentTdr,
    MemoryPaging,
    BackgroundContention,
    CpuSingleCoreBottleneck,
    FrameTimeSpike,
    LegacyBootMode,
    SecureBootOff,
    Tpm20Missing,
    HvciOff,
    DseOff,
    TestSigningOn,
    KernelDebugOn,
    VanguardServiceBlocked,
}

/// Each incident contributes to exactly one category count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum IncidentCategory {
    SuddenPowerLoss,
    ForcedPowerOff,
    PowerDropGpuTimeout,
    Bsod,
    GpuTdr,
    WheaHardwareError,
    StorageResetError,
}

impl IncidentCategory {
    pub const ALL: [Self; 7] = [
        Self::SuddenPowerLoss,
        Self::ForcedPowerOff,
        Self::PowerDropGpuTimeout,
        Self::Bsod,
        Self::GpuTdr,
        Self::WheaHardwareError,
        Self::StorageResetError,
    ];
}

impl From<IncidentCategory> for DiagnosticTag {
    fn from(category: IncidentCategory) -> Self {
        match category {
            IncidentCategory::SuddenPowerLoss => Self::SuddenPowerLoss,
            IncidentCategory::ForcedPowerOff => Self::ForcedPowerOff,
            IncidentCategory::PowerDropGpuTimeout => Self::PowerDropGpuTimeout,
            IncidentCategory::Bsod => Self::Bsod,
            IncidentCategory::GpuTdr => Self::GpuTdr,
            IncidentCategory::WheaHardwareError => Self::WheaHardwareError,
            IncidentCategory::StorageResetError => Self::StorageResetError,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawEventRecord {
    pub timestamp_utc: DateTime<Utc>,
    pub provider: String,
    pub event_id: u32,
    /// From the XML System header, independent of raw XML retention.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_record_id: Option<u64>,
    pub level: u8,
    pub fields: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_xml: Option<String>,
}

/// Compact locator for an event already matched to a hardware counter.
/// Keep the native provider ID distinct from any WER signature.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventLocation {
    pub timestamp_utc: DateTime<Utc>,
    pub provider: String,
    pub event_id: u32,
    pub channel: String,
    pub event_record_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinidumpSummary {
    pub file_name: String,
    pub file_path: String,
    pub timestamp_utc: DateTime<Utc>,
    pub file_size_bytes: u64,
    pub bugcheck_code: Option<u32>,
    pub bugcheck_name: Option<String>,
    pub params: [u64; 4],
    pub parse_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WerReportSummary {
    pub archive_name: String,
    /// Only the archive scanner supplies a path. A WER Application event
    /// may be available even if there is no Report.wer on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_record_id: Option<u64>,
    pub timestamp_utc: DateTime<Utc>,
    pub event_type: String,
    pub code: Option<String>,
    pub params: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Incident {
    pub id: String,
    pub timestamp_utc: DateTime<Utc>,
    pub category: IncidentCategory,
    pub severity: Severity,
    pub tags: Vec<DiagnosticTag>,
    pub primary_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bugcheck_name: Option<String>,
    pub device_or_file: Option<String>,
    pub related_events: Vec<RawEventRecord>,
    pub related_dumps: Vec<MinidumpSummary>,
    pub related_wer: Vec<WerReportSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventSummaryCounts {
    pub by_category: BTreeMap<IncidentCategory, u32>,
    pub normal_shutdown_count: u32,
    pub permission_warnings: Vec<String>,
}

impl Default for EventSummaryCounts {
    fn default() -> Self {
        Self {
            by_category: IncidentCategory::ALL.map(|category| (category, 0)).into(),
            normal_shutdown_count: 0,
            permission_warnings: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventsReport {
    pub summary: EventSummaryCounts,
    pub incidents: Vec<Incident>,
    #[serde(default)]
    pub ungrouped_events: Vec<RawEventRecord>,
    #[serde(default)]
    pub ungrouped_dumps: Vec<MinidumpSummary>,
    #[serde(default)]
    pub ungrouped_wer: Vec<WerReportSummary>,
    #[serde(default)]
    pub collection_errors: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SystemSnapshot {
    pub schema_version: u32,
    pub captured_at_utc: DateTime<Utc>,
    pub lookback_days: u32,
    pub events: Option<EventsReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<UnifiedTimelineReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage: Option<Vec<DriveStorageReport>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuAndDisplayReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<PlatformReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel_sensors: Option<KernelSensorSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensor_tree: Option<UnifiedSensorTreeReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_cpu_degradation: Option<CpuDegradationReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices_drivers: Option<DevicesDriversReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ram_test_report: Option<RamTestReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_memtest86: Option<ImportedMemtest86Report>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correlations: Option<CrossCorrelationSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl SystemSnapshot {
    pub fn new(
        captured_at_utc: DateTime<Utc>,
        lookback_days: u32,
        events: Option<EventsReport>,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            captured_at_utc,
            lookback_days,
            events,
            timeline: None,
            storage: None,
            gpu: None,
            platform: None,
            kernel_sensors: None,
            sensor_tree: None,
            last_cpu_degradation: None,
            devices_drivers: None,
            ram_test_report: None,
            imported_memtest86: None,
            session: None,
            correlations: None,
            warnings: Vec::new(),
        }
    }
}

/// The two observation windows are independent. A newly visible incident can
/// predate the baseline when B includes more history or has better coverage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventComparisonScope {
    pub old_capture_utc: DateTime<Utc>,
    pub new_capture_utc: DateTime<Utc>,
    pub old_days: u32,
    pub new_days: u32,
    pub old_partial: bool,
    pub new_partial: bool,
}

/// Signed changes from the old snapshot to the new snapshot.
/// Absent event reports count as empty. Hardware comparisons are omitted
/// unless both snapshots contain that module.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotDiff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_scope: Option<EventComparisonScope>,
    pub old_summary: Option<EventSummaryCounts>,
    pub new_summary: Option<EventSummaryCounts>,
    pub by_category_delta: BTreeMap<IncidentCategory, i64>,
    pub normal_shutdown_delta: i64,
    pub new_incidents: Vec<Incident>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensor_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_degradation_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valorant_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_changes: Option<Vec<HardwareChange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_changes: Option<Vec<HardwareChange>>,
}

impl SnapshotDiff {
    /// Compare by incident ID so including extra evidence such as XML never
    /// creates a second copy of an existing incident.
    pub fn between(old: &SystemSnapshot, new: &SystemSnapshot) -> Self {
        let old_report = old.events.as_ref();
        let new_report = new.events.as_ref();
        let mut seen: BTreeSet<_> = old_report
            .into_iter()
            .flat_map(|report| &report.incidents)
            .map(|incident| &incident.id)
            .collect();
        let new_incidents = new_report
            .into_iter()
            .flat_map(|report| &report.incidents)
            .filter(|incident| seen.insert(&incident.id))
            .cloned()
            .collect();
        let old_summary = old_report.map(|report| &report.summary);
        let new_summary = new_report.map(|report| &report.summary);
        let count = |summary: Option<&EventSummaryCounts>, category| {
            summary
                .and_then(|s| s.by_category.get(&category))
                .map_or(0, |&n| i64::from(n))
        };
        let by_category_delta = IncidentCategory::ALL
            .map(|category| {
                (
                    category,
                    count(new_summary, category) - count(old_summary, category),
                )
            })
            .into();
        let normal_shutdown_delta = new_summary.map_or(0, |s| i64::from(s.normal_shutdown_count))
            - old_summary.map_or(0, |s| i64::from(s.normal_shutdown_count));
        let (gpu_changes, display_changes) = old
            .gpu
            .as_ref()
            .zip(new.gpu.as_ref())
            .map(|(a, b)| hardware_diff::graphics(a, b))
            .unzip();
        let mut platform_changes = old
            .platform
            .as_ref()
            .zip(new.platform.as_ref())
            .map(|(a, b)| hardware_diff::platform(a, b));
        if let Some((a, b)) = old
            .kernel_sensors
            .as_ref()
            .zip(new.kernel_sensors.as_ref())
            .filter(|(a, b)| a.status.is_active() && b.status.is_active())
        {
            platform_changes
                .get_or_insert_with(Vec::new)
                .extend(hardware_diff::kernel_sensors(a, b));
        }
        let partial = |r: &EventsReport| {
            !r.summary.permission_warnings.is_empty() || !r.collection_errors.is_empty()
        };
        Self {
            event_scope: old_report
                .zip(new_report)
                .map(|(a, b)| EventComparisonScope {
                    old_capture_utc: old.captured_at_utc,
                    new_capture_utc: new.captured_at_utc,
                    old_days: old.lookback_days,
                    new_days: new.lookback_days,
                    old_partial: partial(a),
                    new_partial: partial(b),
                }),
            old_summary: old_summary.cloned(),
            new_summary: new_summary.cloned(),
            by_category_delta,
            normal_shutdown_delta,
            new_incidents,
            event_changes: old_report
                .zip(new_report)
                .map(|(a, b)| hardware_diff::events(a, b)),
            gpu_changes,
            display_changes,
            platform_changes,
            devices_changes: old
                .devices_drivers
                .as_ref()
                .zip(new.devices_drivers.as_ref())
                .map(|(a, b)| hardware_diff::devices(a, b)),
            cpu_degradation_changes: old
                .last_cpu_degradation
                .as_ref()
                .zip(new.last_cpu_degradation.as_ref())
                .map(|(a, b)| hardware_diff::cpu_degradation(a, b)),
            sensor_changes: old
                .sensor_tree
                .as_ref()
                .zip(new.sensor_tree.as_ref())
                .map(|(a, b)| hardware_diff::sensor_tree(a, b)),
            valorant_changes: old
                .platform
                .as_ref()
                .and_then(|p| p.valorant_readiness.as_ref())
                .zip(
                    new.platform
                        .as_ref()
                        .and_then(|p| p.valorant_readiness.as_ref()),
                )
                .map(|(a, b)| hardware_diff::readiness(a, b)),
            timeline_changes: old
                .timeline
                .as_ref()
                .zip(new.timeline.as_ref())
                .map(|(a, b)| hardware_diff::installations(a, b, old.captured_at_utc)),
            storage_changes: old
                .storage
                .as_deref()
                .zip(new.storage.as_deref())
                .map(|(a, b)| hardware_diff::storage(a, b)),
            session_changes: old
                .session
                .as_ref()
                .zip(new.session.as_ref())
                .map(|(a, b)| hardware_diff::session(a, b)),
            correlation_changes: old
                .correlations
                .as_ref()
                .zip(new.correlations.as_ref())
                .map(|(a, b)| hardware_diff::correlations(a, b)),
        }
    }
}
