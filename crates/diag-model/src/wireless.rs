//! User-mode radio, device and event evidence. Identity and connectivity are independent.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirelessDiagnosticsReport {
    pub collected_at_local: String,
    pub days: u32,
    pub inventory_available: bool,
    pub peripherals_available: bool,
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
    pub snapshot: Option<WirelessDropoutSnapshot>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WirelessDropoutSnapshot {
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
}
