//! Stored UTC evidence and optional, read-only readiness measurements.
use crate::{DiagnosticTag, Severity};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct TimelineConfig {
    pub include_app_crashes: bool,
    pub include_usb_churn: bool,
    pub cluster_gap_secs: u64,
}
impl Default for TimelineConfig {
    fn default() -> Self {
        Self {
            include_app_crashes: true,
            include_usb_churn: true,
            cluster_gap_secs: 300,
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum TimelineLane {
    #[default]
    BootPower,
    UpdateServicing,
    DriverService,
    BsodKernel,
    GpuDisplay,
    StorageIo,
    WheaPcie,
    AppCrash,
    UsbPnp,
}

impl TimelineLane {
    pub const ALL: [Self; 9] = [
        Self::BootPower,
        Self::UpdateServicing,
        Self::DriverService,
        Self::BsodKernel,
        Self::GpuDisplay,
        Self::StorageIo,
        Self::WheaPcie,
        Self::AppCrash,
        Self::UsbPnp,
    ];
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum TimelineKind {
    Error,
    Warning,
    #[default]
    Activity,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShutdownOrigin {
    WindowsUpdate,
    UserInitiated,
    InstallerOrApp,
    #[default]
    SystemOrUnknown,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BootMode {
    ColdBoot,
    FastStartup,
    HibernateResume,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimelineEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_record_id: Option<u64>,
    pub timestamp_utc: DateTime<Utc>,
    pub lane: TimelineLane,
    pub kind: TimelineKind,
    pub severity: Severity,
    pub source: String,
    pub code: Option<String>,
    pub summary: String,
    pub details: BTreeMap<String, String>,
    pub incident_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimelineCluster {
    pub index: usize,
    pub start_utc: DateTime<Utc>,
    pub end_utc: DateTime<Utc>,
    pub entry_count: usize,
    pub error_count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnifiedTimelineReport {
    pub lookback_days: u32,
    pub entries: Vec<TimelineEntry>,
    pub clusters: Vec<TimelineCluster>,
    pub lane_counts: BTreeMap<TimelineLane, u32>,
    pub channel_warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReadinessStatus {
    Pass,
    Warn,
    Fail,
    #[default]
    Info,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OverallReadiness {
    Ready,
    #[default]
    ReadyWithWarnings,
    NotReady,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReadinessCheckItem {
    pub id: String,
    pub label: String,
    pub status: ReadinessStatus,
    pub observed_value: String,
    pub related_code: Option<String>,
    pub tag: Option<DiagnosticTag>,
    pub check_location: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VanguardServiceState {
    pub vgk_status: String,
    pub vgk_start_type: String,
    pub vgc_status: String,
    pub vgc_start_type: String,
    pub installed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ValorantReadinessReport {
    pub overall: OverallReadiness,
    pub blocker_count: usize,
    pub warning_count: usize,
    pub checks: Vec<ReadinessCheckItem>,
    pub vanguard_services: VanguardServiceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<crate::ValorantRuntimeEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hvci: Option<crate::HvciReport>,
    pub tags: Vec<DiagnosticTag>,
}
