use crate::PortablePaths;
use diag_model::{DriveMediaKind, SessionConfig, SessionThresholds, TimelineConfig};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "ConfigFile")]
pub struct AppConfig {
    pub update: diag_model::UpdateConfig,
    pub events: EventsConfig,
    pub storage: StorageConfig,
    pub kernel_sensors: KernelSensorsConfig,
    pub sensors: SensorSettings,
    pub cpu_diag: diag_model::CpuDegradationConfig,
    pub ai_gpu_test: diag_model::AiGpuConfig,
    pub ping_test: diag_model::PingTestConfig,
    pub session: SessionSettings,
    pub timeline: TimelineConfig,
}

// Read the original top-level days/format, but always write sectioned TOML.
#[derive(Default, Deserialize)]
#[serde(default)]
struct ConfigFile {
    update: diag_model::UpdateConfig,
    days: Option<u32>,
    format: Option<String>,
    events: EventOverrides,
    storage: StorageConfig,
    kernel_sensors: KernelSensorsConfig,
    sensors: SensorSettings,
    cpu_diag: CpuDefaults,
    ai_gpu_test: diag_model::AiGpuConfig,
    ping_test: diag_model::PingTestConfig,
    session: SessionSettings,
    timeline: TimelineConfig,
}

#[derive(Default, Deserialize)]
struct EventOverrides {
    #[serde(alias = "days")]
    lookback_days: Option<u32>,
    format: Option<String>,
}

impl From<ConfigFile> for AppConfig {
    fn from(mut raw: ConfigFile) -> Self {
        raw.ai_gpu_test.fp16_ratio_pct = raw.ai_gpu_test.fp16_ratio_pct.min(100);
        raw.update.rules_check_interval_mins = raw.update.rules_check_interval_mins.max(30);
        // An earlier offline build may have saved an empty, unbound owner.
        // Inherit the identity compiled into a later official release.
        if raw.update.repo_owner.is_empty() {
            raw.update.repo_owner = diag_model::UpdateConfig::default().repo_owner;
        }
        Self {
            update: raw.update,
            events: EventsConfig {
                lookback_days: raw
                    .events
                    .lookback_days
                    .or(raw.days)
                    .unwrap_or(EventsConfig::default().lookback_days),
                format: raw.events.format.or(raw.format),
            },
            storage: raw.storage,
            kernel_sensors: raw.kernel_sensors,
            sensors: raw.sensors,
            cpu_diag: raw.cpu_diag.resolve(),
            ai_gpu_test: raw.ai_gpu_test,
            ping_test: raw.ping_test,
            session: raw.session,
            timeline: raw.timeline,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EventsConfig {
    #[serde(alias = "days")]
    pub lookback_days: u32,
    pub format: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KernelSensorsConfig {
    #[serde(alias = "enable_on_startup")]
    pub auto_enable: bool,
    pub auto_prompt_bundled_installer: bool,
    pub strict_module_hash_only: bool,
    pub poll_interval_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SensorSettings {
    pub poll_interval_ms: u64,
}
impl Default for SensorSettings {
    fn default() -> Self {
        Self {
            poll_interval_ms: 1000,
        }
    }
}

// Partial TOML settings inherit the selected preset. Omitting loops from a
// settings file must never turn a finite test into continuous execution.
#[derive(Default, Deserialize)]
#[serde(default)]
struct CpuDefaults {
    preset: diag_model::DegradationPreset,
    loops: Option<u32>,
    core_selection: diag_model::CoreSelectionPreset,
    selected_core_indices: Vec<usize>,
    stages: Option<Vec<diag_model::WorkloadStageConfig>>,
    failure_policy: diag_model::FailurePolicy,
    pkg_temp_limit_c: Option<i32>,
}
impl CpuDefaults {
    fn resolve(self) -> diag_model::CpuDegradationConfig {
        let mut c = self.preset.to_config();
        c.loops = self.loops.or(c.loops);
        c.core_selection = self.core_selection;
        c.selected_core_indices = self.selected_core_indices;
        if let Some(stages) = self.stages {
            // Keep explicit user selections unchanged. A pre-upgrade list can
            // still expose the new row for manual opt-in in the settings UI.
            let setup = diag_model::WorkloadKind::WindowsSetupSimulation;
            let missing = !stages.iter().any(|s| s.kind == setup);
            let default_setup = c.stages.iter().find(|s| s.kind == setup).cloned();
            c.stages = stages;
            if missing && let Some(mut stage) = default_setup {
                stage.enabled = false;
                c.stages.push(stage);
            }
        }
        c.failure_policy = self.failure_policy;
        if let Some(limit) = self.pkg_temp_limit_c {
            c.pkg_temp_limit_c = limit;
        }
        c
    }
}

impl Default for KernelSensorsConfig {
    fn default() -> Self {
        Self {
            auto_enable: true,
            auto_prompt_bundled_installer: true,
            strict_module_hash_only: false,
            poll_interval_ms: 1000,
        }
    }
}

impl Default for EventsConfig {
    fn default() -> Self {
        Self {
            lookback_days: 14,
            format: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    #[serde(alias = "nvme_temp_limit")]
    pub nvme_temp_limit_c: i32,
    #[serde(alias = "sata_temp_limit")]
    pub sata_temp_limit_c: i32,
    #[serde(alias = "hdd_temp_limit")]
    pub hdd_temp_limit_c: i32,
    pub block_timeout_ms: u32,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            nvme_temp_limit_c: 70,
            sata_temp_limit_c: 60,
            hdd_temp_limit_c: 55,
            block_timeout_ms: 3000,
        }
    }
}

impl StorageConfig {
    pub fn limit(&self, kind: DriveMediaKind) -> i32 {
        match kind {
            DriveMediaKind::Nvme => self.nvme_temp_limit_c,
            DriveMediaKind::SataSsd => self.sata_temp_limit_c,
            DriveMediaKind::Hdd | DriveMediaKind::Unknown => self.hdd_temp_limit_c,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionSettings {
    pub default_duration_secs: u32,
    pub interval_ms: u32,
    pub enable_etw_present: bool,
    pub enable_etw_dpc: bool,
    #[serde(flatten)]
    pub thresholds: SessionThresholds,
}

impl Default for SessionSettings {
    fn default() -> Self {
        let config = SessionConfig::default();
        Self {
            default_duration_secs: config.duration_secs,
            interval_ms: config.interval_ms,
            enable_etw_present: config.enable_etw_present,
            enable_etw_dpc: config.enable_etw_dpc,
            thresholds: config.thresholds,
        }
    }
}

impl SessionSettings {
    pub fn config(&self) -> SessionConfig {
        SessionConfig {
            duration_secs: self.default_duration_secs,
            interval_ms: self.interval_ms,
            enable_etw_present: self.enable_etw_present,
            enable_etw_dpc: self.enable_etw_dpc,
            thresholds: self.thresholds.clone(),
            ..Default::default()
        }
    }
}

pub(crate) const CONFIG_LIMIT: u64 = 1 << 20;

pub(crate) fn read_config(path: &std::path::Path) -> io::Result<String> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "ConfigFileType"));
    }
    let mut text = String::new();
    fs::File::open(path)?
        .take(CONFIG_LIMIT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > CONFIG_LIMIT {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "ConfigTooLarge"));
    }
    Ok(text)
}

impl AppConfig {
    pub fn validate(&self) -> io::Result<()> {
        self.cpu_diag.validate()?;
        self.ai_gpu_test.validate()?;
        self.ping_test.validate()?;
        let invalid = |key| io::Error::new(io::ErrorKind::InvalidInput, key);
        if !matches!(self.sensors.poll_interval_ms, 500 | 1000 | 2000) {
            return Err(invalid("sensors.poll_interval_ms"));
        }
        if !(250..=60_000).contains(&self.kernel_sensors.poll_interval_ms) {
            return Err(invalid("kernel_sensors.poll_interval_ms"));
        }
        if self.events.lookback_days == 0 {
            return Err(invalid("events.lookback_days"));
        }
        if !matches!(
            self.events.format.as_deref(),
            None | Some("table" | "json" | "md")
        ) {
            return Err(invalid("events.format"));
        }
        if self.timeline.cluster_gap_secs > i64::MAX as u64 / 1000 {
            return Err(invalid("timeline.cluster_gap_secs"));
        }
        let storage = &self.storage;
        if !(1..u32::MAX).contains(&storage.block_timeout_ms) {
            return Err(invalid("storage.block_timeout_ms"));
        }
        if ![
            storage.nvme_temp_limit_c,
            storage.sata_temp_limit_c,
            storage.hdd_temp_limit_c,
        ]
        .into_iter()
        .all(|v| (1..=125).contains(&v))
        {
            return Err(invalid("storage.temp_limit_c"));
        }
        self.session.config().validate()
    }

    /// With save_default_if_missing disabled no directories or files are
    /// created. Explicit creation never replaces an existing file.
    pub fn load(paths: &PortablePaths, save_default_if_missing: bool) -> io::Result<Self> {
        let path = paths.config();
        let invalid = |err| io::Error::new(io::ErrorKind::InvalidData, err);
        let text = match read_config(path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let defaults = Self::default();
                if !save_default_if_missing {
                    return Ok(defaults);
                }
                let output = paths.checked_root()?.join("config.toml");
                let contents =
                    toml::to_string_pretty(&defaults).map_err(|err| invalid(err.to_string()))?;
                match fs::File::create_new(&output) {
                    Ok(mut file) => {
                        if let Err(err) = file.write_all(contents.as_bytes()) {
                            drop(file);
                            let _ = fs::remove_file(output);
                            return Err(err);
                        }
                        return Ok(defaults);
                    }
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => read_config(path)?,
                    Err(err) => return Err(err),
                }
            }
            Err(err) => return Err(err),
        };
        let config: Self = toml::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|err| invalid(err.to_string()))?;
        config.validate()?;
        Ok(config)
    }
}

// TOML diagnostic messages can contain entire input lines. Surface only the
// location or validated settings key, never the user's configuration values.
pub fn config_error_detail(err: &io::Error) -> String {
    let raw = err.to_string();
    if !matches!(
        err.kind(),
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput
    ) {
        return format!(" IO={:?}", err.kind());
    }
    match raw.as_str() {
        "ConfigFileType" => " expected a regular file".to_owned(),
        "ConfigTooLarge" => " maximum 1 MiB".to_owned(),
        "ui" => " key=ui".to_owned(),
        "duration_secs" => " key=session.default_duration_secs".to_owned(),
        "interval_ms" => " key=session.interval_ms".to_owned(),
        "thresholds" => " key=session.thresholds".to_owned(),
        key if err.kind() == io::ErrorKind::InvalidInput
            && key.len() <= 96
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':')) =>
        {
            format!(" key={key}")
        }
        _ => raw
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("TOML parse error at line "))
            .and_then(|location| location.split_once(", column "))
            .and_then(|(line, column)| {
                Some((line.parse::<usize>().ok()?, column.parse::<usize>().ok()?))
            })
            .map_or_else(
                || " expected UTF-8 TOML".to_owned(),
                |(line, column)| format!(" line={line} column={column}"),
            ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_messages_show_locations_without_exposing_input() {
        let err =
            toml::from_str::<AppConfig>("[events]\nlookback_days = 'DO_NOT_ECHO'").unwrap_err();
        let msg = config_error_detail(&io::Error::new(io::ErrorKind::InvalidData, err.to_string()));
        assert!(msg.contains("line=2") && !msg.contains("DO_NOT_ECHO"));
        assert_eq!(
            config_error_detail(&io::Error::new(
                io::ErrorKind::InvalidInput,
                "timeline.cluster_gap_secs"
            )),
            " key=timeline.cluster_gap_secs"
        );
        assert_eq!(
            config_error_detail(&io::Error::new(
                io::ErrorKind::PermissionDenied,
                "private path"
            )),
            " IO=PermissionDenied"
        );
    }
    #[test]
    fn portable_config_roundtrip_and_legacy_migration() {
        let paths = PortablePaths::new(
            std::env::current_exe()
                .unwrap()
                .with_file_name(format!("core-config-{}", std::process::id())),
        );
        fs::create_dir(paths.base()).unwrap();
        let defaults = AppConfig::load(&paths, false).unwrap();
        assert!(!paths.config().exists());
        assert_eq!(AppConfig::load(&paths, true).unwrap(), defaults);
        assert_eq!(AppConfig::load(&paths, false).unwrap(), defaults);

        let legacy = "\u{feff}days = 5\nformat = 'md'\n[storage]\nnvme_temp_limit = 66\nhdd_temp_limit = 53\n[session]\ninterval_ms = 250\ndpc_us = 1500.0\nenable_etw_present = false";
        fs::write(paths.config(), legacy).unwrap();
        let config = AppConfig::load(&paths, true).unwrap();
        assert_eq!(fs::read_to_string(paths.config()).unwrap(), legacy);
        assert_eq!(config.events.lookback_days, 5);
        assert_eq!(config.events.format.as_deref(), Some("md"));
        assert_eq!(config.storage.limit(DriveMediaKind::Nvme), 66);
        assert_eq!(config.storage.limit(DriveMediaKind::SataSsd), 60);
        assert_eq!(config.storage.limit(DriveMediaKind::Hdd), 53);
        assert_eq!(config.session.interval_ms, 250);
        assert!(!config.session.config().enable_etw_present);
        assert_eq!(config.session.config().thresholds.dpc_us, 1500.);
        assert_eq!(config.session.config().thresholds.vram_ratio, 0.95);
        fs::write(paths.config(), toml::to_string_pretty(&config).unwrap()).unwrap();
        assert_eq!(AppConfig::load(&paths, false).unwrap(), config);
        fs::remove_file(paths.config()).unwrap();
        fs::remove_dir(paths.base()).unwrap();
    }

    #[test]
    fn timeline_defaults_and_independent_overrides() {
        let legacy: AppConfig = toml::from_str("[events]\nlookback_days = 7").unwrap();
        assert_eq!(legacy.timeline, TimelineConfig::default());
        let partial: AppConfig = toml::from_str("[timeline]\ninclude_app_crashes = false").unwrap();
        assert!(partial.timeline.include_usb_churn && !partial.timeline.include_app_crashes);
        assert_eq!(partial.timeline.cluster_gap_secs, 300);
        let explicit: AppConfig =
            toml::from_str("[timeline]\ncluster_gap_secs = 30\ninclude_usb_churn = false").unwrap();
        assert!(explicit.timeline.include_app_crashes && !explicit.timeline.include_usb_churn);
        assert_eq!(explicit.timeline.cluster_gap_secs, 30);
        assert_eq!(
            toml::from_str::<AppConfig>(&toml::to_string(&explicit).unwrap()).unwrap(),
            explicit
        );
    }
    #[test]
    fn existing_stage_lists_gain_a_disabled_setup_without_more_load() {
        let c: AppConfig = toml::from_str(
            "[cpu_diag]\n[[cpu_diag.stages]]\nkind='ShaderWarmup'\nenabled=true\nduration_secs=5",
        )
        .unwrap();
        assert_eq!(c.cpu_diag.stages.len(), 2);
        assert!(c.cpu_diag.stages[0].runnable());
        let setup = &c.cpu_diag.stages[1];
        assert_eq!(setup.kind, diag_model::WorkloadKind::WindowsSetupSimulation);
        assert!(!setup.enabled);
        assert_eq!(setup.duration_secs, 25);
        assert!(
            AppConfig::default()
                .cpu_diag
                .stages
                .last()
                .unwrap()
                .runnable()
        );
    }
    #[test]
    fn partial_cpu_config_inherits_finite_correct_preset() {
        let c: AppConfig = toml::from_str("[cpu_diag]\npreset='Standard'").unwrap();
        assert_eq!(c.cpu_diag.loops, Some(4));
        assert_eq!(c.cpu_diag.stages[0].duration_secs, 15);
        assert!(c.validate().is_ok());
    }
    #[test]
    fn pawnio_migrates_startup_flag_and_ignores_obsolete_block_setting() {
        let old: AppConfig =
            toml::from_str("[kernel_sensors]\nenable_on_startup=false\nblock_on_anticheat=false")
                .unwrap();
        assert!(old.validate().is_ok());
        assert!(!old.kernel_sensors.auto_enable);
        let fresh: AppConfig = toml::from_str("[kernel_sensors]\npoll_interval_ms=500").unwrap();
        assert!(
            fresh.kernel_sensors.auto_enable && fresh.kernel_sensors.auto_prompt_bundled_installer
        );
        assert!(!fresh.kernel_sensors.strict_module_hash_only);
        assert!(
            toml::from_str::<AppConfig>("[kernel_sensors]\nstrict_module_hash_only=3").is_err()
        );
    }

    #[test]
    fn rejects_invalid_thresholds_and_intervals() {
        for source in [
            "[cpu_diag]\nloops=51",
            "[cpu_diag]\npkg_temp_limit_c=115",
            "[kernel_sensors]\npoll_interval_ms=0",
            "[sensors]\npoll_interval_ms=200",
            "[kernel_sensors]\npoll_interval_ms=60001",
            "[session]\ninterval_ms = 99",
            "[session]\ninterval_ms = 501",
            "[session]\ncopy_pct = nan",
            "[session]\nframe_spike_factor = 1.0",
            "[events]\nlookback_days = 0",
            "[storage]\nblock_timeout_ms = 0",
            "[storage]\nnvme_temp_limit_c = 126",
        ] {
            let config: AppConfig = toml::from_str(source).unwrap();
            assert!(config.validate().is_err(), "{source}");
        }
    }
}
