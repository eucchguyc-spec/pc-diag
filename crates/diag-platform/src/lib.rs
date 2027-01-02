//! Read-only platform and PnP inventory, plus process-local RAM and GPU diagnostics.
#[cfg(windows)]
pub mod ai_gpu;
#[cfg(windows)]
pub mod cpu_topology;
#[cfg(windows)]
pub mod devices;
#[cfg(windows)]
pub mod kernel_sensors;
#[cfg(windows)]
pub mod network_ping;
#[cfg(windows)]
pub mod ram;
#[cfg(windows)]
pub mod rma_clone;
#[cfg(windows)]
pub mod window_preview;
#[cfg(windows)]
pub mod wireless;

/// Lightweight identity only. Never enumerate devices or check services here.
#[cfg(windows)]
pub fn sensor_identity() -> std::io::Result<diag_model::PlatformReport> {
    smbios::read()
}
pub mod smbios;
pub use smbios::parse_raw_smbios;
#[cfg(windows)]
mod readiness;
#[cfg(windows)]
mod system;
#[cfg(windows)]
pub use readiness::{check_valorant_readiness, collect_valorant_runtime};

/// CLI entry point. Query Device Guard, ten preflight checks and a passive
/// runtime snapshot without a full SMBIOS, display or PnP inventory.
#[cfg(windows)]
pub fn collect_readiness() -> diag_model::ValorantReadinessReport {
    let mut platform = diag_model::PlatformReport::default();
    system::collect_guard(&mut platform);
    check_valorant_readiness(&platform.flags)
}

#[cfg(windows)]
pub fn collect(
    adapters: &[diag_model::GpuAdapterReport],
    include_disabled: bool,
) -> diag_model::PlatformReport {
    let mut report = smbios::read().unwrap_or_else(|err| {
        let mut report = diag_model::PlatformReport {
            smbios_available: Some(false),
            ..Default::default()
        };
        let source = format!("SMBIOS:{:?}", err.kind());
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            report.permission_warnings.push(source);
        } else {
            report.warnings.push(source);
        }
        report
    });
    report.tags.extend(report.memory.tags.iter().copied());
    report.include_disabled = include_disabled;
    system::collect(&mut report, adapters, include_disabled);
    report.valorant_readiness = Some(check_valorant_readiness(&report.flags));
    report.tags.sort_unstable();
    report.tags.dedup();
    report
}

/// Read SMBIOS once at session startup without enumerating PnP devices.
#[cfg(windows)]
pub fn memory_tags() -> std::io::Result<Vec<diag_model::DiagnosticTag>> {
    Ok(smbios::read()?.memory.tags)
}
