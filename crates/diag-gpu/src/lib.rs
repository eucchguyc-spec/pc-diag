//! Read-only GPU and active display inventory.
#[cfg(windows)]
mod adapters;
#[cfg(windows)]
pub use adapters::{SensorGpu, SessionGpu};
#[cfg(windows)]
mod display;
#[cfg(windows)]
mod nvapi;

#[cfg(windows)]
fn luid(id: windows::Win32::Foundation::LUID) -> String {
    let bits = (u64::from(id.HighPart as u32) << 32) | u64::from(id.LowPart);
    format!("0x{bits:016X}")
}

#[cfg(windows)]
pub fn inventory(warnings: &mut Vec<String>) -> Vec<diag_model::GpuAdapterReport> {
    let mut inventory = adapters::collect(warnings, false);
    for gpu in &mut inventory {
        adapters::classify(gpu);
    }
    inventory
}

#[cfg(windows)]
pub fn collect() -> diag_model::GpuAndDisplayReport {
    let mut report = diag_model::GpuAndDisplayReport::default();
    report.adapters = adapters::collect(&mut report.warnings, true);
    report.adapters_complete = Some(report.warnings.is_empty());
    display::collect(&mut report);
    nvapi::enrich(&mut report);
    for gpu in &mut report.adapters {
        adapters::classify(gpu);
    }
    report
        .tags
        .extend(report.adapters.iter().flat_map(|a| a.tags.iter().copied()));
    report
        .tags
        .extend(report.displays.iter().flat_map(|d| d.tags.iter().copied()));
    report.tags.sort_unstable();
    report.tags.dedup();
    report.warnings.sort();
    report.warnings.dedup();
    report
}

const CLOCK_REASONS: [(u64, &str, bool); 11] = [
    (0x001, "GpuIdle", false),
    (0x002, "ApplicationsClocksSetting", false),
    (0x004, "SwPowerCap", true),
    (0x008, "HwSlowdown", true),
    (0x010, "SyncBoost", false),
    (0x020, "SwThermalSlowdown", true),
    (0x040, "HwThermalSlowdown", true),
    (0x080, "HwPowerBrakeSlowdown", true),
    (0x100, "DisplayClockSetting", false),
    (0x200, "BoardLimit", true),
    (0x400, "Reliability", true),
];

pub fn throttle_active(raw: u64) -> bool {
    CLOCK_REASONS
        .iter()
        .any(|&(bit, _, active)| active && raw & bit != 0)
}
