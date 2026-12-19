//! Optional hardware telemetry. A missing reading is distinct from a numeric zero.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Release identities shared by the importer, loader and signed updater.
pub const PAWNIO_INSTALLER_SHA256: &str =
    "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032";
pub const PAWNIO_MODULES_VERSION: &str = "0.2.12";
pub const PAWNIO_MODULES: [(&str, &str); 6] = [
    (
        "IntelMSR.bin",
        "30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12",
    ),
    (
        "AMDFamily17.bin",
        "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91",
    ),
    (
        "RyzenSMU.bin",
        "301d9ca397108e09f31bfbd5ac4c9bb4f352a5de68532c32db3ba7ddcde93450",
    ),
    (
        "LpcIO.bin",
        "b3896a1cab0d808fca31fe2ebcae045d59dac690da87b17c858bb8da357eb45e",
    ),
    (
        "SmbusI801.bin",
        "a0f7d066e7efda28c0e754c1f52dbd8dc280d388ba8575b514a80cb67490530c",
    ),
    (
        "SmbusPIIX4.bin",
        "91f9b4b1c39e3d399ce48477a89d8f6bd3e58a2241064a4daec3a1513dff56e5",
    ),
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PawnioAdvisory {
    pub detected_anti_cheats: Vec<String>,
    pub detection_error: Option<String>,
    pub custom_modules: Vec<PawnioModuleInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModuleTrust {
    OfficialVerified,
    /// Runtime identity of a replacement module, including newer upstream builds.
    CustomModule,
    /// Offline ZIP import result. Kept for existing import clients.
    UnlistedVersion,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PawnioModuleInfo {
    pub name: String,
    pub sha256: String,
    pub trust: ModuleTrust,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PawnioStatus {
    #[default]
    Disabled,
    ActiveAttached,
    ActiveManaged,
    ActiveAttachedSystem {
        dll_path: PathBuf,
        detected_version: String,
    },
    /// Inventory only. Counts represent validated module images in memory.
    ReadySystem {
        version: String,
        modules_loaded: usize,
        modules_total: usize,
    },
    ReadyPortableLocal {
        version: String,
        modules_loaded: usize,
        modules_total: usize,
    },
    MissingPawnIoDriver,
    BundledInstallerReady,
    SystemDriverReadyMissingModules {
        missing_modules: Vec<String>,
    },
    MissingPortableModules {
        missing_modules: Vec<String>,
    },
    SignatureOrTrustError {
        reason: String,
    },
    RequiresElevation,
    UnlistedModules {
        modules: Vec<PawnioModuleInfo>,
    },
    /// Legacy snapshot value only. New sessions report advisory metadata separately.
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
        matches!(
            self,
            Self::ActiveAttached | Self::ActiveManaged | Self::ActiveAttachedSystem { .. }
        )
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

/// Evidence for one SMBus address. A missing reply alone does not establish
/// whether the DIMM has a thermal sensor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DimmThermalStatus {
    #[default]
    Unknown,
    /// DDR4 SPD does not advertise a thermal sensor.
    NotAdvertised,
    /// DDR4 SPD advertises a thermal sensor but its identity was not confirmed.
    Advertised,
    /// A TSOD responded with an unrecognized manufacturer / device ID.
    Unrecognized,
    ReadFailed,
    InvalidValue,
    Disabled,
    Valid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DimmThermalProbe {
    /// One-based SMBus index, independent of firmware slot order.
    pub index: u8,
    pub spd_header: Option<u16>,
    pub spd_memory_type: Option<u8>,
    pub ddr4_spd_thermal: Option<bool>,
    pub tsod_manufacturer: Option<u16>,
    pub tsod_device: Option<u16>,
    pub status: DimmThermalStatus,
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
    #[serde(flatten)]
    pub advisory: PawnioAdvisory,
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
    /// Rejected raw EC tachometer words. Never include in RPM statistics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_fans: Vec<FanReading>,
    pub dimm_temps: Vec<TempReading>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dimm_probes: Vec<DimmThermalProbe>,
    pub voltages: Vec<VoltageReading>,
}

impl Default for KernelSensorSnapshot {
    fn default() -> Self {
        Self {
            sampled_at_utc: DateTime::UNIX_EPOCH,
            status: PawnioStatus::Disabled,
            cpu_vendor: "Unknown".into(),
            advisory: PawnioAdvisory::default(),
            cpu_package_temp_c: None,
            cpu_max_core_temp_c: None,
            cpu_core_temps: Vec::new(),
            cpu_package_power_w: None,
            cpu_vcore_v: None,
            superio_chip: None,
            board_temps: Vec::new(),
            fans: Vec::new(),
            rejected_fans: Vec::new(),
            dimm_temps: Vec::new(),
            dimm_probes: Vec::new(),
            voltages: Vec::new(),
        }
    }
}
