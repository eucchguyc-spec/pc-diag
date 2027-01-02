//! User-mode radio, device and event evidence. Identity and connectivity are independent.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirelessDiagnosticsReport {
    pub collected_at_local: String,
    pub days: u32,
    pub inventory_available: bool,
    pub lan_inventory_available: bool,
    pub peripherals_available: bool,
    pub lan_adapters: Vec<LanAdapterInfo>,
    pub wifi_adapters: Vec<WirelessAdapterInfo>,
    pub bluetooth_adapters: Vec<BluetoothAdapterInfo>,
    pub peripherals: Vec<BluetoothPeripheral>,
    pub usb_anomalies: Vec<UsbAnomalyDevice>,
    pub bthserv_status: String,
    pub bthserv_start_type: String,
    pub quadrant: WirelessQuadrantAssessment,
    pub power_audit: Vec<PowerAuditItem>,
    pub recent_events: Vec<WirelessEventRecord>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LanOperStatus {
    Up,
    Down,
    Disconnected,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanMibCounters {
    pub in_errors: u64,
    pub in_discards: u64,
    pub out_errors: u64,
    pub out_discards: u64,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
}

impl LanMibCounters {
    /// Resetting a driver can restart its counters at zero.
    pub fn delta(&self, earlier: &Self) -> Self {
        Self {
            in_errors: self.in_errors.saturating_sub(earlier.in_errors),
            in_discards: self.in_discards.saturating_sub(earlier.in_discards),
            out_errors: self.out_errors.saturating_sub(earlier.out_errors),
            out_discards: self.out_discards.saturating_sub(earlier.out_discards),
            tx_bytes: self.tx_bytes.saturating_sub(earlier.tx_bytes),
            rx_bytes: self.rx_bytes.saturating_sub(earlier.rx_bytes),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanAdapterInfo {
    pub instance_id: String,
    pub name: String,
    /// Zero when the driver has no live network interface.
    pub interface_luid: u64,
    pub is_present: bool,
    pub cm_prob_code: u32,
    pub vid_pid: Option<String>,
    pub chipset_hint: Option<String>,
    pub driver_provider: Option<String>,
    pub driver_version: Option<String>,
    pub driver_date: Option<String>,
    pub oper_status: LanOperStatus,
    pub link_speed_mbps: Option<u64>,
    pub max_capability_mbps: Option<u64>,
    pub is_speed_degraded: bool,
    pub mib_available: bool,
    pub mib_counters: LanMibCounters,
    pub eee_enabled: Option<bool>,
}

impl LanAdapterInfo {
    pub fn online(&self) -> bool {
        self.is_present && self.cm_prob_code == 0
    }

    /// Only a connected wire has a negotiated speed. Retain the highest
    /// directly observed speed if it exceeds the model-based estimate.
    pub fn set_link(&mut self, status: LanOperStatus, mbps: Option<u64>) {
        self.oper_status = status;
        self.link_speed_mbps =
            mbps.filter(|&n| n > 0 && self.online() && status == LanOperStatus::Up);
        self.max_capability_mbps = self.max_capability_mbps.max(self.link_speed_mbps);
        self.is_speed_degraded = matches!(
            (self.link_speed_mbps, self.max_capability_mbps),
            (Some(1..=100), Some(1000..))
        );
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirelessAdapterInfo {
    pub instance_id: String,
    pub name: String,
    pub status: String,
    pub is_present: bool,
    pub cm_prob_code: u32,
    pub vid: Option<String>,
    pub pid: Option<String>,
    pub chip_vendor: String,
    pub driver_provider: Option<String>,
    pub driver_version: Option<String>,
    pub driver_date: Option<String>,
    pub interface_type: String,
    pub interface_guid: Option<String>,
    pub link_state: String,
    pub radio_state: String,
    pub bthserv_status: String,
    pub bthserv_start_type: String,
}

pub type BluetoothAdapterInfo = WirelessAdapterInfo;

impl WirelessAdapterInfo {
    /// A switched-off radio or a disassociated WLAN link is not a missing controller.
    pub fn online(&self) -> bool {
        self.is_present && self.cm_prob_code == 0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BluetoothPeripheral {
    pub instance_id: String,
    pub name: String,
    pub connected: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsbAnomalyDevice {
    pub instance_id: String,
    pub name: String,
    pub is_present: bool,
    pub cm_prob_code: u32,
    pub vid: Option<String>,
    pub pid: Option<String>,
    pub suspected_bt_channel: bool,
    pub descriptor_failure: bool,
}

impl UsbAnomalyDevice {
    pub fn unknown_name(name: &str) -> bool {
        let upper = name.to_ascii_uppercase();
        [
            "UNKNOWN USB DEVICE",
            "未知的 USB",
            "不明的 USB",
            "无法识别的 USB",
            "無法辨識的 USB",
            "未知 USB 裝置",
            "未知 USB 设备",
        ]
        .iter()
        .any(|s| upper.contains(s))
    }

    /// A matching vendor alone is not evidence that a peripheral is a radio.
    pub fn unknown_code_43(&self) -> bool {
        self.is_present
            && self.cm_prob_code == 43
            && (self.descriptor_failure || Self::unknown_name(&self.name))
    }

    pub fn suspect_43(&self) -> bool {
        self.is_present
            && self.cm_prob_code == 43
            && (self.suspected_bt_channel || self.unknown_code_43())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WirelessQuadrant {
    WifiDownBtOk,
    WifiOkBtDown,
    BothDown,
    #[default]
    BothPresentWithIssues,
    Healthy,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirelessQuadrantAssessment {
    pub quadrant_id: WirelessQuadrant,
    pub headline: String,
    pub likely_causes: Vec<String>,
    pub next_checks: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PowerRiskLevel {
    Ok,
    Warning,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerAuditItem {
    pub key: String,
    pub label: String,
    pub current_value: String,
    pub risk_level: PowerRiskLevel,
    pub explanation: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirelessEventRecord {
    pub timestamp_utc: DateTime<Utc>,
    pub timestamp_local: String,
    pub channel: String,
    pub event_record_id: Option<u64>,
    pub provider: String,
    pub event_id: u32,
    pub level: u8,
    pub summary: String,
    pub rule_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WirelessChange {
    LanLinkFlap,
    LanLinkRestored,
    LanSpeedDrop,
    LanControllerDropout,
    ControllerDropout,
    ControllerRestored,
    PeripheralDisconnect,
    PeripheralReconnect,
    WifiDisconnected,
    WifiConnected,
    #[default]
    Status,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirelessIncident {
    pub id: u64,
    pub timestamp_utc: DateTime<Utc>,
    pub timestamp_local: String,
    pub kind: WirelessChange,
    pub trigger: String,
    pub detail: String,
    pub lan_instance_id: Option<String>,
    pub lan_recovery_ms: Option<u64>,
    pub snapshot: Option<WirelessDropoutSnapshot>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirelessDropoutSnapshot {
    pub lan: Vec<LanAdapterInfo>,
    pub previous_lan: Option<LanAdapterInfo>,
    pub lan_mib_delta: Option<LanMibCounters>,
    pub wifi: Vec<WirelessAdapterInfo>,
    pub bluetooth: Vec<BluetoothAdapterInfo>,
    pub usb_anomalies: Vec<UsbAnomalyDevice>,
    pub new_usb_43: bool,
    pub temperatures: WirelessTemperatures,
    pub events: Vec<WirelessEventRecord>,
    /// False during the trailing window, and if monitoring stopped early.
    pub window_complete: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirelessTemperatures {
    pub cpu_c: Option<f32>,
    pub gpu_c: Option<f32>,
    pub board_c: Option<f32>,
    pub system_c: Option<f32>,
}

#[cfg(test)]
#[test]
fn older_wireless_objects_are_readable_without_assuming_presence() {
    let r: WirelessDiagnosticsReport =
        serde_json::from_str(r#"{"wifi_adapters":[{"name":"Wi-Fi"}]}"#).unwrap();
    assert!(!r.wifi_adapters[0].online());
    assert!(!r.inventory_available);
    assert!(r.recent_events.is_empty());
    assert!(r.lan_adapters.is_empty());
}

#[test]
fn negotiated_speed_requires_an_active_link_and_known_capability() {
    for (max, speed, warn) in [
        (1000, 100, true),
        (2500, 100, true),
        (100, 100, false),
        (2500, 1000, false),
    ] {
        let mut a = LanAdapterInfo {
            is_present: true,
            max_capability_mbps: Some(max),
            ..Default::default()
        };
        a.set_link(LanOperStatus::Up, Some(speed));
        assert_eq!(a.is_speed_degraded, warn);
        a.set_link(LanOperStatus::Disconnected, Some(100));
        assert_eq!(a.link_speed_mbps, None);
        assert!(!a.is_speed_degraded);
    }
}
