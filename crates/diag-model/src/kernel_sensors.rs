//! Optional hardware telemetry. A missing reading is distinct from a numeric zero.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PawnioStatus {
    #[default]
    Disabled,
    ActiveAttached,
    ActiveManaged,
    BlockedByAntiCheat {
        detected: Vec<String>,
    },
    DriverFilesMissing,
    LoadFailed {
        reason: String,
    },
}

impl PawnioStatus {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::ActiveAttached | Self::ActiveManaged)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TempReading {
    pub label: String,
    pub celsius: f32,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FanReading {
    pub label: String,
    pub rpm: u32,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoltageReading {
    pub label: String,
    pub volts: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KernelSensorSnapshot {
    pub sampled_at_utc: DateTime<Utc>,
    pub status: PawnioStatus,
    pub cpu_vendor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_package_temp_c: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_max_core_temp_c: Option<f32>,
    pub cpu_core_temps: Vec<TempReading>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_package_power_w: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_vcore_v: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superio_chip: Option<String>,
    pub board_temps: Vec<TempReading>,
    pub fans: Vec<FanReading>,
    pub dimm_temps: Vec<TempReading>,
    pub voltages: Vec<VoltageReading>,
}

impl Default for KernelSensorSnapshot {
    fn default() -> Self {
        Self {
            sampled_at_utc: DateTime::UNIX_EPOCH,
            status: PawnioStatus::Disabled,
            cpu_vendor: "Unknown".into(),
            cpu_package_temp_c: None,
            cpu_max_core_temp_c: None,
            cpu_core_temps: Vec::new(),
            cpu_package_power_w: None,
            cpu_vcore_v: None,
            superio_chip: None,
            board_temps: Vec::new(),
            fans: Vec::new(),
            dimm_temps: Vec::new(),
            voltages: Vec::new(),
        }
    }
}
