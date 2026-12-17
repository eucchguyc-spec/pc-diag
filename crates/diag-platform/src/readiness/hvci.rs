//! Policy, running services and recent file checks answer different questions.
//! In particular, a historical block does not explain a disabled setting.
use super::*;
use diag_model::{HvciReport, HvciSources, HvciState};
use windows::Win32::System::WindowsProgramming::CODEINTEGRITY_OPTION_HVCI_KMCI_AUDITMODE_ENABLED as AUDIT;

fn state(ci: Option<u32>, src: &HvciSources, vbs: &str) -> HvciState {
    use HvciState::*;
    let observations = [
        ci.map(|v| v & HVCI != 0),
        src.wmi_running,
        src.volatile_enabled,
    ];
    let on = observations.contains(&Some(true));
    let off = observations.contains(&Some(false));
    if on && (off || matches!(vbs, "Disabled" | "EnabledNotRunning")) {
        return ConflictingEvidence;
    }
    // The CI audit option is independent of the enabled bit. Do not infer
    // full enforcement from an auditing kernel.
    if ci.is_some_and(|v| v & AUDIT != 0) {
        return AuditMode;
    }
    if on {
        return Running;
    }
    if !off {
        return Unknown;
    }

    // A pending configuration is distinct from an inactive configuration.
    // Group Policy and CSP values describe requested state, not precedence.
    let policies = [src.policy, src.mdm_policy];
    let wants_on = src.scenario_enabled == Some(true)
        || src.wmi_configured == Some(true)
        || policies.iter().any(|v| matches!(v, Some(1 | 2)));
    let wants_off = src.scenario_enabled == Some(false) || policies.contains(&Some(0));
    match (wants_on, wants_off) {
        (true, true) => ConflictingEvidence,
        (true, false) => ConfiguredNotRunning,
        (false, true) => OffBySetting,
        _ => Off,
    }
}

pub(super) fn assess(e: &Evidence, flags: &PlatformFlags) -> (Item, HvciReport) {
    use HvciState::*;
    let ci = e.ci.as_ref().ok().copied();
    let src = flags.hvci_sources.clone().unwrap_or_default();
    let state = state(ci, &src, &flags.vbs_status);
    let windows11 =
        e.os.as_ref()
            .is_ok_and(|os| os.major == 10 && os.build >= 22000);
    let (caption, check) = match state {
        Running => ("Running", "msinfo32 > 虛擬化型安全性 > 執行中的服務"),
        OffBySetting => (
            "Off (setting)",
            "Windows 安全性 > 裝置安全性 > 核心隔離 > 記憶體完整性",
        ),
        ConfiguredNotRunning => (
            "Configured, off",
            "重新啟動狀態 / Windows 安全性 > 核心隔離 > 不相容的驅動程式 / CodeIntegrity > Operational",
        ),
        ConflictingEvidence => (
            "Conflicting data",
            "msinfo32 > 虛擬化型安全性 / Device Guard 原則 / 重新啟動狀態",
        ),
        AuditMode => (
            "Audit mode",
            "CodeIntegrity > Operational / Device Guard 原則",
        ),
        Off => (
            "Off",
            "Windows 安全性 > 裝置安全性 > 核心隔離 > 記憶體完整性",
        ),
        Unknown => (
            e.ci.as_ref()
                .err()
                .map(String::as_str)
                .unwrap_or("Unavailable"),
            "msinfo32 > 虛擬化型安全性 / Win32_DeviceGuard / Code Integrity",
        ),
    };
    let status = match state {
        Unknown | ConflictingEvidence | AuditMode => Warn,
        _ if ci.is_none() => Warn,
        Running => Pass,
        _ if windows11 || e.os.is_err() => Warn,
        _ => Info,
    };
    let value = format!("{caption} · VBS {}", flags.vbs_status);
    let mut item = row("hvci", "HVCI / VBS", value, status, check);
    if windows11 && matches!(state, OffBySetting | ConfiguredNotRunning | Off) {
        // VAN9005 addresses the prerequisites for VBS. A failed HVCI
        // verification has its own conditional restriction code.
        let firmware_gap = flags.vbs_status == "EnabledNotRunning"
            && (e.uefi == Ok(false) || matches!(e.tpm, Ok(Tpm::V12 | Tpm::Missing)));
        let reference = if firmware_gap {
            "VAN9005"
        } else {
            "VAN: RESTRICTION: 5"
        };
        item = issue(item, Tag::HvciOff, Some(reference));
    }
    let result = HvciReport {
        state,
        vbs_status: flags.vbs_status.clone(),
        ci_options: ci,
        ci_error: e.ci.as_ref().err().cloned(),
        sources: src,
        ..Default::default()
    };
    (item, result)
}
