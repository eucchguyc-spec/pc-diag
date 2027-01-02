//! Local device evidence, independent of the event log and any active workload.
mod inventory;
mod power;
mod radio;
pub(crate) use radio::Wlan;
mod lan;
pub use inventory::lan_eee_enabled;
pub use lan::{is_physical_lan, lan_mib};
pub mod watcher;

use diag_model::WirelessDiagnosticsReport as Report;

pub fn collect_inventory() -> Report {
    collect(true)
}

/// Status reconciliation never opens logs, requests a network scan or reads the power plan.
pub fn collect_live() -> Report {
    collect(false)
}

fn collect(full: bool) -> Report {
    let mut report = Report::default();
    (report.bthserv_status, report.bthserv_start_type) =
        crate::readiness::bluetooth_service_state();
    if report.bthserv_status == "Unknown" || report.bthserv_start_type == "Unknown" {
        report
            .warnings
            .push("無法完整讀取 bthserv 狀態或啟動設定。".into());
    }
    let settings = inventory::scan(&mut report, full);
    if full {
        report
            .power_audit
            .extend(power::audit(&settings, &report.bthserv_start_type));
    }
    radio::enrich(&mut report, full);
    report
}
