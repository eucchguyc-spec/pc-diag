//! Portable diagnostic jobs, cross-device event matching and report export.
pub mod ai_gpu;
pub mod cache_ops;
pub mod memtest86_import;
#[cfg(windows)]
mod ram;
pub mod ram_export;
#[cfg(windows)]
pub mod ram_worker;
pub mod rma_clone;

#[cfg(windows)]
mod benchmark;
#[cfg(windows)]
pub use diag_cpu_diag::worker_entry;
#[cfg(windows)]
pub use diag_platform::window_preview;
#[cfg(windows)]
#[doc(hidden)]
pub fn load_cpu_preview()
-> std::io::Result<(diag_model::CpuTopologyMap, diag_model::MicrocodeAssessment)> {
    use std::io::{self, Read};
    #[derive(serde::Deserialize)]
    struct Preview {
        topology: diag_model::CpuTopologyMap,
        microcode: diag_model::MicrocodeAssessment,
    }
    let path = PortablePaths::current()?
        .base()
        .join("data/qa/cpu-preview.json");
    let mut bytes = vec![];
    std::fs::File::open(path)?
        .take(1_048_577)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 1_048_576 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let p: Preview = serde_json::from_slice(&bytes)?;
    Ok((p.topology, p.microcode))
}
mod capture;
mod completion;
pub use completion::should_show_completion_popup;
#[cfg(windows)]
pub mod completion_alert;
mod config;
mod display_clock;
#[cfg(windows)]
pub mod network_ping;
pub mod ping_triage;
pub mod wireless;
pub use display_clock::DisplayClock;
mod controller;
mod rule_query;
pub mod rules_scheduler;
pub use diag_model::KnownErrorsIndex;
pub use rule_query::{apply_device_rules, device_rule, rule_query};
#[cfg(windows)]
mod devices;
#[cfg(windows)]
mod update;
#[cfg(windows)]
pub use devices::collect_devices_drivers;
#[cfg(windows)]
pub use update::SkipOutcome;
/// Debug renderer input, kept separate from the real monitoring paths.
#[cfg(windows)]
#[doc(hidden)]
pub fn load_devices_preview() -> std::io::Result<diag_model::DevicesDriversReport> {
    use std::io::{self, Read};
    let path = PortablePaths::current()?
        .base()
        .join("data/qa/devices-preview.json");
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(4_194_305)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 4_194_304 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let report: diag_model::DevicesDriversReport = serde_json::from_slice(&bytes)?;
    if report.auto_refresh_enabled || report.devices.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(report)
}
mod correlate;
#[cfg(windows)]
mod cpu_diag;
mod export;
#[cfg(windows)]
mod heavy;
#[cfg(windows)]
mod kernel_sensors;
#[cfg(windows)]
mod sensor_tree;
#[cfg(windows)]
pub use sensor_tree::{CoreSample, CpuMemorySample, SensorInputs, SensorTreeCollector};
mod sensor_format;
pub use sensor_format::{
    pawnio_service_hint, sensor_issue_detail, sensor_issue_label, sensor_tree_text,
};
#[cfg(windows)]
#[doc(hidden)]
pub fn load_sensor_preview() -> std::io::Result<diag_model::UnifiedSensorTreeReport> {
    // Only called by the debug renderer. No native telemetry or config access.
    use std::io::{self, Read};
    let path = PortablePaths::current()?
        .base()
        .join("data/qa/tree-sample.json");
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(2_097_153)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 2_097_152 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let tree: diag_model::UnifiedSensorTreeReport = serde_json::from_slice(&bytes)?;
    if tree.pawnio_status != diag_model::PawnioStatus::Disabled || tree.nodes.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(tree)
}
#[cfg(windows)]
pub mod native_jump;
mod paths;
#[cfg(windows)]
mod volumes;

#[cfg(windows)]
pub use benchmark::DriveLease;
pub use capture::{SnapshotModule, TaskProgress, collect_full_snapshot};
pub use config::{
    AppConfig, EventsConfig, KernelSensorsConfig, SensorSettings, SessionSettings, StorageConfig,
    config_error_detail,
};
pub use controller::{DiagController, DiagEvent, TaskHandle};
pub use correlate::{VolumeMap, correlate};
pub use diag_events::format_delta_ms;
#[cfg(windows)]
pub use diag_platform::kernel_sensors::{inspect_pawnio, pawnio_advisory, run_pawnio_installer};
#[cfg(windows)]
mod pawnio_import;
#[cfg(windows)]
pub use diag_session::{
    PickerUpdate, WindowPickerSession, enumerate_visible_windows, start_click_window_picker,
    start_delayed_foreground_capture,
};
pub use diag_storage::grading::{SurfaceBucket, thresholds, worst_case_pool};
pub use export::{
    diff_snapshots, export_snapshot_json, export_snapshot_markdown, write_snapshot_markdown,
};
pub use paths::PortablePaths;
#[cfg(windows)]
pub use pawnio_import::{ModuleImportError, ModuleImportReport, import_pawnio_modules_zip};
#[cfg(windows)]
pub mod security;
mod surface;
pub use surface::{SurfaceCell, SurfaceMap};
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod desktop_session;
#[cfg(windows)]
pub use desktop::{
    Export, FileKind, ProcessInfo, pick_pawnio_zip, report_startup_error, title_bar_visible,
};
#[cfg(windows)]
pub use diag_session::hud::Corner as HudCorner;
mod preferences;
pub use preferences::UiPreferences;
