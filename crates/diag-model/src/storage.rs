//! Platform-independent storage telemetry. None denotes unavailable data.
use std::collections::BTreeMap;

use crate::DiagnosticTag;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum DriveMediaKind {
    #[default]
    Unknown = 0,
    Nvme = 1,
    SataSsd = 2,
    Hdd = 3,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum HealthGrade {
    #[default]
    Excellent = 0,
    Good = 1,
    Caution = 2,
    Warning = 3,
    Danger = 4,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum ScanMode {
    #[default]
    Full = 0,
    AllocatedOnly = 1,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum ScanStatus {
    #[default]
    Scanning = 0,
    Verifying = 1,
    Interrupted = 2,
    Complete = 3,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum CellGrade {
    #[default]
    Unscanned = 0,
    Excellent = 1,
    Good = 2,
    Normal = 3,
    Poor = 4,
    Severe = 5,
    Damaged = 6,
    SkippedUnallocated = 7,
    Suspect = 8,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PcieLinkInfo {
    pub current_gen: Option<u8>,
    pub current_width: Option<u8>,
    pub max_gen: Option<u8>,
    pub max_width: Option<u8>,
    pub is_downgraded: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NvmeSmartData {
    pub critical_warning: u8,
    pub temperature_c: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature_sensor_1_c: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature_sensor_2_c: Option<i32>,
    /// Raw NVMe SMART log 02h Sensor 1 and 2. Zero denotes an unimplemented
    /// sensor, unlike a nonzero rejected value or an older snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature_sensors_kelvin: Option<[u16; 2]>,
    pub available_spare_pct: Option<u8>,
    pub available_spare_threshold_pct: Option<u8>,
    pub percentage_used: Option<u8>,
    pub data_units_read: u128,
    pub data_units_written: u128,
    pub host_writes_tb: Option<f64>,
    pub power_on_hours: Option<u64>,
    pub unsafe_shutdowns: Option<u64>,
    pub media_errors: u64,
    pub error_info_log_entries: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NvmeErrorEntry {
    pub error_count: u64,
    pub submission_queue_id: u16,
    pub command_id: u16,
    pub status: u16,
    pub parameter_error_location: u16,
    pub lba: u64,
    pub namespace_id: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AtaDeviceStatistics {
    /// Device Statistics 04h, General Statistics page 01h, logical sectors.
    pub logical_sectors_read: Option<u64>,
    pub logical_sectors_written: Option<u64>,
    pub source: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AtaSmartData {
    pub source: Option<String>,
    pub threshold_source: Option<String>,
    pub reallocated_sectors: Option<u64>,
    pub pending_sectors: Option<u64>,
    pub uncorrectable_sectors: Option<u64>,
    pub udma_crc_errors: Option<u64>,
    pub spin_retry_count: Option<u64>,
    pub temperature_c: Option<i32>,
    pub power_on_hours: Option<u64>,
    pub wear_level_used_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_statistics: Option<AtaDeviceStatistics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_host_reads_tb: Option<f64>,
    pub total_host_writes_tb: Option<f64>,
    pub thresholds: BTreeMap<u8, u8>,
    pub normalized: BTreeMap<u8, u8>,
    pub worst: BTreeMap<u8, u8>,
    pub raw_attributes: BTreeMap<u8, u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SelfTestRecord {
    /// Device capability, independent of log access and permission to start.
    pub supported: bool,
    pub nvme_oacs: Option<u16>,
    /// None when no log was requested, e.g. a controller without support.
    pub log_readable: Option<bool>,
    pub source: Option<String>,
    pub error: Option<String>,
    pub in_progress: bool,
    /// Completion reported for an active test. ATA reports in 10% steps.
    pub progress_pct: Option<u8>,
    pub last_status: String,
    pub last_lba: Option<u64>,
    pub last_power_on_hours: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct P3LHealthResult {
    pub wear_score: f64,
    pub integrity: f64,
    pub scan_score: f64,
    pub multiplier: f64,
    pub health: u8,
    pub grade: HealthGrade,
    pub scan_not_probed: bool,
    pub remaining_life_suppressed: bool,
    pub firmware_untrusted: bool,
    pub remaining_days: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HddHealthResult {
    pub health: u8,
    pub grade: HealthGrade,
    pub deductions: BTreeMap<String, u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DriveEventBinding {
    pub device_index: u32,
    pub device_path: String,
    pub model: String,
    pub serial: String,
    pub disk_7_11_51: u32,
    pub ntfs_55_137: u32,
    pub smart_unsafe_shutdowns: Option<u64>,
    pub system_kp41_count: u32,
    /// Kernel-Power records sharing an incident with this disk's own I/O errors.
    #[serde(default)]
    pub correlated_kp41: u32,
    pub latest_event_utc: Option<chrono::DateTime<chrono::Utc>>,
    /// Includes the system-wide Kernel-Power 41 records counted below.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub event_locations: Vec<crate::EventLocation>,
    pub stornvme_129: u32,
    pub disk_153: u32,
    pub disk_7: u32,
    pub disk_11: u32,
    pub disk_51: u32,
    pub ntfs_55: u32,
    pub ntfs_137: u32,
    pub whea_17: u32,
    pub kernel_power_41: u32,
    pub unsafe_shutdowns: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HealthScoreDeduction {
    pub category: String,
    pub reason: String,
    pub delta: i16,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DriveStorageReport {
    pub controller_vendor_id: Option<u32>,
    pub controller_device_id: Option<u32>,
    pub device_index: u32,
    pub device_path: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub capacity_bytes: u64,
    pub sector_size: u32,
    pub media_kind: DriveMediaKind,
    pub pcie_link: Option<PcieLinkInfo>,
    pub nvme_smart: Option<NvmeSmartData>,
    pub nvme_error_log: Vec<NvmeErrorEntry>,
    pub ata_smart: Option<AtaSmartData>,
    pub self_test: Option<SelfTestRecord>,
    pub ssd_health: Option<P3LHealthResult>,
    /// Pure hardware baseline, meaningful only when smart_score_available is true.
    #[serde(default)]
    pub smart_health_score: u8,
    #[serde(default)]
    pub smart_score_available: bool,
    /// A measured surface scan is neither a SMART attribute nor a Windows event.
    #[serde(default)]
    pub scan_health_penalty: u8,
    #[serde(default)]
    pub event_stability_penalty: u8,
    #[serde(default)]
    pub event_penalty_capped: bool,
    #[serde(default)]
    pub score_breakdown: Vec<HealthScoreDeduction>,
    #[serde(default)]
    pub health_grade_note: String,
    pub hdd_health: Option<HddHealthResult>,
    pub tags: Vec<DiagnosticTag>,
    pub linked_event_counts: Option<DriveEventBinding>,
    pub scan: Option<SurfaceScanSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_benchmark: Option<crate::DriveBenchmarkReport>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SurfaceScanSummary {
    pub mode: ScanMode,
    pub status: ScanStatus,
    pub bytes_total: u64,
    pub bytes_processed: u64,
    pub bytes_scanned: u64,
    pub cell_count: u32,
    pub bytes_per_cell: u64,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub cv: Option<f64>,
    pub slow_ratio: f64,
    pub damaged_cells: u32,
    pub slow_cells: u32,
    pub pending_cells: u32,
    pub skipped_cells: u32,
    pub samples_seen: u64,
    pub samples_retained: u32,
    pub read_failures: u32,
    pub reverified_false_positives: u32,
    pub thermal_throttle_events: u32,
    pub peak_temp_c: Option<i32>,
    pub checkpoint_path: String,
    pub elapsed_ms: u64,
    pub unbuffered: bool,
}
