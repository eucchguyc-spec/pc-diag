//! Current Windows device state and timestamped evidence are separate.
//! A missing driver property is not sufficient evidence for Device Manager Code 28.
use crate::DiagnosticTag;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub enum DeviceSubsystem {
    Usb,
    Display,
    Storage,
    Network,
    Audio,
    ChipsetSystem,
    HumanInput,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceHealthStatus {
    Healthy,
    Problem {
        problem_code: u32,
        code_name: String,
    },
    Disabled,
    NotStarted,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Eq)]
#[serde(default)]
pub struct UsbDeviceDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<String>,
    pub is_descriptor_failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_speed: Option<String>,
    pub is_superspeed_capable_downgraded: bool,
    pub recent_disconnect_count: u32,
    pub has_disconnect_storm: bool,
    pub has_recent_error: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Eq)]
#[serde(default)]
pub struct DeviceEntry {
    pub instance_id: String,
    pub friendly_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    pub class_name: String,
    pub subsystem: DeviceSubsystem,
    pub status: DeviceHealthStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_inf: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_binary_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_signed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usb_detail: Option<UsbDeviceDetail>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_note: Option<String>,
    pub causes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_location: Option<String>,
}

/// Timing evidence for one Kernel-PnP 219. The state at collection time
/// cannot establish whether a particular historical retry succeeded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Eq)]
pub struct UmdfBootEvidence {
    pub boot_record_id: u64,
    pub retry_record_id: u64,
    pub after_boot_ms: u32,
    pub after_retry_us: u32,
    pub process_id: u32,
    pub thread_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_status: Option<DeviceHealthStatus>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Eq)]
#[serde(default)]
pub struct UsbEventAnomaly {
    pub timestamp_utc: DateTime<Utc>,
    pub channel: String,
    pub event_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_record_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<String>,
    pub occurrences: u32,
    pub kind: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub umdf_boot: Option<UmdfBootEvidence>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default, Eq)]
#[serde(default)]
pub struct DeviceLiveDelta {
    pub triggered_at_utc: DateTime<Utc>,
    pub newly_problem_ids: Vec<String>,
    pub newly_connected_ids: Vec<String>,
    pub disconnected_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Eq)]
#[serde(default)]
pub struct DevicesDriversReport {
    pub collected_at_utc: DateTime<Utc>,
    pub auto_refresh_enabled: bool,
    pub total_devices: usize,
    pub problem_device_count: usize,
    pub usb_device_count: usize,
    pub usb_error_count: usize,
    pub missing_driver_count: usize,
    pub devices: Vec<DeviceEntry>,
    pub recent_usb_events: Vec<UsbEventAnomaly>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_delta: Option<DeviceLiveDelta>,
    pub tags: Vec<DiagnosticTag>,
    pub inventory_complete: bool,
    pub warnings: Vec<String>,
}

impl Default for DevicesDriversReport {
    fn default() -> Self {
        Self {
            collected_at_utc: DateTime::UNIX_EPOCH,
            auto_refresh_enabled: true,
            total_devices: 0,
            problem_device_count: 0,
            usb_device_count: 0,
            usb_error_count: 0,
            missing_driver_count: 0,
            devices: vec![],
            recent_usb_events: vec![],
            live_delta: None,
            tags: vec![],
            inventory_complete: true,
            warnings: vec![],
        }
    }
}

/// Match whole hardware ID tokens, not arbitrary substrings in instance serials.
pub fn usb_vid_pid(id: &str) -> Option<(String, String)> {
    let upper = id.to_ascii_uppercase();
    let hardware = upper
        .strip_prefix(r"USB\")
        .or_else(|| upper.strip_prefix(r"HID\"))?
        .split('\\')
        .next()?;
    fn part(s: &str, prefix: &str) -> Option<String> {
        let value = s.split('&').find_map(|p| p.strip_prefix(prefix))?;
        (value.len() == 4 && value.bytes().all(|c| c.is_ascii_hexdigit())).then(|| value.into())
    }
    Some((part(hardware, "VID_")?, part(hardware, "PID_")?))
}

impl DeviceEntry {
    pub fn is_problem(&self) -> bool {
        matches!(self.status, DeviceHealthStatus::Problem { .. })
    }
    pub fn is_usb(&self) -> bool {
        self.subsystem == DeviceSubsystem::Usb || self.usb_detail.is_some()
    }
    pub fn usb_error(&self) -> bool {
        self.is_usb()
            && (self.is_problem()
                || matches!(self.status, DeviceHealthStatus::NotStarted)
                || self.usb_detail.as_ref().is_some_and(|u| {
                    u.is_descriptor_failed
                        || u.is_superspeed_capable_downgraded
                        || u.has_disconnect_storm
                        || u.has_recent_error
                }))
    }
    pub fn is_abnormal(&self) -> bool {
        self.is_problem()
            || matches!(self.status, DeviceHealthStatus::NotStarted)
            || self.usb_error()
    }
    pub fn has_driver(&self) -> bool {
        [
            &self.driver_inf,
            &self.driver_service,
            &self.driver_binary_path,
            &self.driver_version,
            &self.driver_provider,
        ]
        .iter()
        .any(|p| p.as_ref().is_some_and(|v| !v.is_empty()))
    }
    pub fn problem_code(&self) -> Option<u32> {
        match self.status {
            DeviceHealthStatus::Problem { problem_code, .. } => Some(problem_code),
            DeviceHealthStatus::Disabled => Some(22),
            _ => None,
        }
    }
    pub fn status_label(&self) -> String {
        match self.status {
            DeviceHealthStatus::Problem { problem_code, .. } => format!("Code {problem_code}"),
            DeviceHealthStatus::Healthy => "OK".into(),
            DeviceHealthStatus::Disabled => "Code 22 (Disabled)".into(),
            DeviceHealthStatus::NotStarted => "Not started".into(),
            DeviceHealthStatus::Unknown => "Unknown".into(),
        }
    }
    pub fn matches_query(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        let matches = |v: &str| v.to_lowercase().contains(&q);
        matches(&self.friendly_name)
            || matches(&self.instance_id)
            || matches(&self.class_name)
            || matches(&self.status_label())
            || [
                &self.driver_binary_path,
                &self.driver_inf,
                &self.driver_service,
                &self.driver_provider,
                &self.driver_version,
                &self.driver_date,
                &self.manufacturer,
            ]
            .iter()
            .any(|s| s.as_deref().is_some_and(matches))
            || self
                .usb_detail
                .as_ref()
                .and_then(|u| u.reported_speed.as_deref())
                .is_some_and(matches)
            || matches!(&self.status,DeviceHealthStatus::Problem{code_name,..} if matches(code_name))
    }
    pub fn driver_file(&self) -> Option<&str> {
        let path = self.driver_binary_path.as_deref()?.trim();
        let file = path
            .strip_prefix('"')
            .and_then(|p| p.split_once('"').map(|(f, _)| f))
            .unwrap_or(path);
        file.rsplit(['\\', '/']).next().filter(|p| !p.is_empty())
    }
    fn priority(&self) -> (u8, u8) {
        use DeviceSubsystem::*;
        let state = if self.is_problem() {
            0
        } else if self.usb_error() {
            1
        } else if self.status == DeviceHealthStatus::NotStarted {
            2
        } else if self.status == DeviceHealthStatus::Disabled {
            4
        } else {
            3
        };
        (
            state,
            match self.subsystem {
                Display => 0,
                Storage => 1,
                Network => 2,
                ChipsetSystem => 3,
                Audio => 4,
                Usb => 5,
                HumanInput => 6,
                Other => 7,
            },
        )
    }
}

impl DevicesDriversReport {
    pub fn summarize(&mut self) {
        use DiagnosticTag::{DeviceProblemCode, MissingDeviceDriver, UsbErrorOrDisconnect};
        self.total_devices = self.devices.len();
        self.problem_device_count = self.devices.iter().filter(|d| d.is_problem()).count();
        self.missing_driver_count = self
            .devices
            .iter()
            .filter(|d| d.problem_code() == Some(28))
            .count();
        self.usb_device_count = self.devices.iter().filter(|d| d.is_usb()).count();
        let mut issues: BTreeSet<_> = self
            .devices
            .iter()
            .filter(|d| d.usb_error())
            .map(|d| d.instance_id.to_ascii_uppercase())
            .collect();
        // Retain disconnected devices with confirmed storms. Do not promote each
        // normal configuration or start message to a current device failure.
        for event in &self.recent_usb_events {
            if event.kind == "UsbDisconnectStorm"
                && let Some(id) = &event.device_instance_id
            {
                issues.insert(id.to_ascii_uppercase());
            }
        }
        self.usb_error_count = issues.len();
        self.tags.retain(|tag| {
            !matches!(
                tag,
                DeviceProblemCode | MissingDeviceDriver | UsbErrorOrDisconnect
            )
        });
        for (count, tag) in [
            (self.problem_device_count, DeviceProblemCode),
            (self.missing_driver_count, MissingDeviceDriver),
            (self.usb_error_count, UsbErrorOrDisconnect),
        ] {
            if count > 0 {
                self.tags.push(tag);
            }
        }
        self.devices.sort_by(|a, b| {
            a.priority()
                .cmp(&b.priority())
                .then_with(|| a.friendly_name.cmp(&b.friendly_name))
                .then_with(|| a.instance_id.cmp(&b.instance_id))
        });
        self.recent_usb_events.sort_by(|a, b| {
            b.timestamp_utc
                .cmp(&a.timestamp_utc)
                .then_with(|| b.event_record_id.cmp(&a.event_record_id))
        });
        self.recent_usb_events.truncate(200);
    }
}
