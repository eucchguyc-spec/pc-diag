//! Portable hardware contracts. A missing reading is never inferred from a
//! zero counter or a failed optional provider.
use crate::{DiagnosticTag, PcieLinkInfo};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuTelemetryProvider {
    Nvml,
    Adl,
    #[default]
    DxgiOnly,
}

/// A missing status means no call was made. NVML and NVAPI status codes
/// use separate namespaces. Raw thermal samples are signed 1/256 °C.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotspotProbe {
    pub nvml_core_c: Option<i32>,
    pub nvml_v_status: Option<i32>,
    pub nvml_legacy_status: Option<i32>,
    pub nvapi_info_status: Option<i32>,
    pub nvapi_sample_status: Option<i32>,
    pub nvapi_result: Option<String>,
    pub core_channel: Option<u8>,
    pub hotspot_channel: Option<u8>,
    pub core_q8: Option<i32>,
    pub hotspot_q8: Option<i32>,
}

impl HotspotProbe {
    /// Simultaneous core and hotspot samples. Q8 is exactly representable in f64.
    pub fn paired_celsius(&self) -> Option<(f64, f64)> {
        if self.nvapi_info_status != Some(0) || self.nvapi_sample_status != Some(0) {
            return None;
        }
        let (a, b) = (self.core_q8?, self.hotspot_q8?);
        (a > 0 && b >= a && b < 255 * 256).then_some((f64::from(a) / 256.0, f64::from(b) / 256.0))
    }
}

/// Results of the public NVML field and thermal queries. Missing status
/// means no result was available, e.g. a missing symbol or a skipped call.
/// Field 82 reports GPU memory temperature without specifying the sensor
/// placement. Only target 2 from thermal settings is a memory reading.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryTempProbe {
    pub nvml_query_status: Option<i32>,
    pub nvml_field_status: Option<i32>,
    pub nvml_thermal_status: Option<i32>,
    pub thermal_targets: Vec<i32>,
    pub memory_target_c: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WddmVoltageStatus {
    NodeMetadataUnavailable,
    Not3dNode,
    QueryFailed,
    ZeroReported,
    OutOfRange,
    Valid,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuTelemetry {
    pub provider: GpuTelemetryProvider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_voltage_v: Option<f64>,
    /// Raw WDDM 3D engine value, including zero or out-of-range readings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wddm_voltage_mv: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wddm_voltage_status: Option<WddmVoltageStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_temp_probe: Option<MemoryTempProbe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_junction_temp_c: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graphics_clock_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_clock_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_load_pct: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_controller_pct: Option<u32>,
    /// Device-wide usage, distinct from the calling process's DXGI budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_used_bytes: Option<u64>,
    /// Zero-based hardware indices. Failed queries retain empty positions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fan_rpms: Vec<Option<u32>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fan_percents: Vec<Option<u32>>,
    /// Instantaneous NVML sample, independent of the OS device properties.
    pub nvml_pcie_link: Option<PcieLinkInfo>,
    pub core_temp_c: Option<i32>,
    pub hotspot_temp_c: Option<i32>,
    pub hotspot_source: Option<String>,
    pub hotspot_probe: Option<HotspotProbe>,
    pub thermal_delta_c: Option<i32>,
    pub fan_rpm: Option<u32>,
    pub fan_percent: Option<u32>,
    pub power_watts: Option<f64>,
    pub power_limit_watts: Option<f64>,
    pub throttle_reasons_raw: Option<u64>,
    pub throttle_reasons_flags: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuAdapterReport {
    pub adapter_index: u32,
    pub luid: String,
    /// Additional DXGI identities confirmed to map to the same PCI endpoint.
    pub alias_luids: Vec<String>,
    pub instance_id: Option<String>,
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub subsystem_id: u32,
    pub is_discrete: bool,
    pub is_software: bool,
    pub vram_dedicated_bytes: u64,
    pub vram_shared_bytes: u64,
    pub vram_current_usage_bytes: Option<u64>,
    pub vram_budget_bytes: Option<u64>,
    pub vram_usage_ratio: Option<f64>,
    pub driver_version: Option<String>,
    pub driver_date: Option<String>,
    pub wddm_version: Option<String>,
    pub pcie_link: Option<PcieLinkInfo>,
    pub speed_downgraded: bool,
    pub telemetry: Option<GpuTelemetry>,
    pub tags: Vec<DiagnosticTag>,
}

/// Capability, availability at the applied mode, and runtime state are
/// independent. An EDID without a recognized VRR declaration proves none of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VrrEvidence {
    pub edid: Option<bool>,
    pub capabilities_status: Option<i32>,
    pub capabilities_flags: Option<u8>,
    pub state_status: Option<i32>,
    pub state_flags: Option<u32>,
    pub currently_capable: Option<bool>,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayOutputReport {
    pub display_name: String,
    pub monitor_name: Option<String>,
    pub monitor_device_path: Option<String>,
    pub is_primary: bool,
    pub adapter_luid: String,
    pub adapter_name: String,
    pub adapter_is_discrete: bool,
    pub width: u32,
    pub height: u32,
    pub current_refresh_hz: f64,
    pub max_refresh_hz_at_current_res: Option<f64>,
    pub hdr_supported: Option<bool>,
    pub hdr_enabled: Option<bool>,
    pub vrr_supported: Option<bool>,
    pub vrr: VrrEvidence,
    pub mpo_supported: Option<bool>,
    pub tags: Vec<DiagnosticTag>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuAndDisplayReport {
    pub adapters_complete: Option<bool>,
    pub displays_complete: Option<bool>,
    pub adapters: Vec<GpuAdapterReport>,
    pub displays: Vec<DisplayOutputReport>,
    pub mpo_registry_disabled: Option<bool>,
    pub tags: Vec<DiagnosticTag>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BiosInfo {
    pub vendor: String,
    pub version: String,
    pub release_date: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BaseboardInfo {
    pub manufacturer: String,
    pub product: String,
    pub version: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryDimmInfo {
    pub slot_locator: String,
    pub bank_locator: String,
    pub populated: bool,
    pub capacity_bytes: u64,
    pub manufacturer: Option<String>,
    pub part_number: Option<String>,
    pub memory_type: String,
    pub rated_speed_mts: Option<u32>,
    pub configured_speed_mts: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryTopologyReport {
    pub total_slots: usize,
    pub populated_slots: usize,
    pub total_capacity_bytes: u64,
    pub dimms: Vec<MemoryDimmInfo>,
    pub tags: Vec<DiagnosticTag>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlatformFlags {
    pub resizable_bar: Option<bool>,
    pub gpu_large_bar_bytes: Option<u64>,
    pub vbs_status: String,
    pub hvci_memory_integrity: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hvci_sources: Option<crate::HvciSources>,
    pub fast_startup_enabled: Option<bool>,
    pub active_power_plan_guid: Option<String>,
    pub active_power_plan_name: Option<String>,
}

impl Default for PlatformFlags {
    fn default() -> Self {
        Self {
            resizable_bar: None,
            gpu_large_bar_bytes: None,
            vbs_status: "Unknown".to_owned(),
            hvci_memory_integrity: None,
            hvci_sources: None,
            fast_startup_enabled: None,
            active_power_plan_guid: None,
            active_power_plan_name: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceProblemEntry {
    pub instance_id: String,
    pub friendly_name: String,
    pub class_name: String,
    pub vendor_id: Option<u32>,
    pub device_id: Option<u32>,
    pub problem_code: u32,
    pub problem_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsbChurnDevice {
    pub instance_id: String,
    pub event_count: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsbPnpChurnSummary {
    pub lookback_hours: u32,
    pub disconnect_reconnect_events: u32,
    pub top_devices: Vec<UsbChurnDevice>,
    pub log_accessible: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlatformReport {
    pub smbios_available: Option<bool>,
    pub device_scan_complete: Option<bool>,
    pub include_disabled: bool,
    pub bios: Option<BiosInfo>,
    pub baseboard: Option<BaseboardInfo>,
    pub memory: MemoryTopologyReport,
    pub flags: PlatformFlags,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valorant_readiness: Option<crate::ValorantReadinessReport>,
    pub device_problems: Vec<DeviceProblemEntry>,
    pub usb_pnp_churn: UsbPnpChurnSummary,
    pub tags: Vec<DiagnosticTag>,
    pub permission_warnings: Vec<String>,
    pub warnings: Vec<String>,
}
