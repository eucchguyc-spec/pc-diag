//! Read-only readiness probe. Absence, a refused query and a measured off
//! state are distinct evidence. Classification is deterministic and offline.
mod boot;
mod history;
mod hvci;
mod native;
mod services;
#[cfg(test)]
mod tests;
mod tpm;

use diag_model::{
    DiagnosticTag as Tag, OverallReadiness, PlatformFlags, ReadinessCheckItem as Item,
    ReadinessStatus::{self as Status, Fail, Info, Pass, Warn},
    ValorantReadinessReport, VanguardServiceState,
};
use windows::Win32::System::WindowsProgramming::{
    CODEINTEGRITY_OPTION_DEBUGMODE_ENABLED as CI_DEBUG, CODEINTEGRITY_OPTION_ENABLED as CI_ENABLED,
    CODEINTEGRITY_OPTION_HVCI_KMCI_ENABLED as HVCI, CODEINTEGRITY_OPTION_TESTSIGN as TEST_SIGN,
};

/// Failure text contains the API or unavailable source, never a guessed value.
type Probe<T> = Result<T, String>;

#[derive(Debug, Clone, Copy)]
struct Os {
    major: u32,
    build: u32,
    workstation: bool,
    arch: &'static str,
}

pub(crate) fn native_x64_build() -> Option<u32> {
    let os = native::version().ok()?;
    (os.arch == "x64" && os.major >= 10).then_some(os.build)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    Gpt,
    Mbr,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tpm {
    V20,
    V12,
    Missing,
    ServiceDisabled,
}

#[derive(Debug, Clone)]
enum Service {
    Missing,
    Unknown(String),
    Present {
        state: Probe<&'static str>,
        start: Probe<&'static str>,
    },
}

struct Evidence {
    os: Probe<Os>,
    uefi: Probe<bool>,
    layout: Probe<Layout>,
    secure_boot: Probe<Option<bool>>,
    efi: Option<Probe<bool>>,
    tpm: Probe<Tpm>,
    ci: Probe<u32>,
    debugger: Probe<bool>,
    dma: Probe<bool>,
    vgk: Service,
    vgc: Service,
}

/// Only diagnostic metadata is queried. No service, firmware, BCD,
/// TPM security state or registry configuration is changed.
pub fn check_valorant_readiness(flags: &PlatformFlags) -> ValorantReadinessReport {
    let (vgk, vgc) = services::read();
    let mut report = evaluate(
        &Evidence {
            os: native::version(),
            uefi: boot::uefi(),
            layout: boot::windows_disk(),
            secure_boot: boot::secure_boot(),
            efi: boot::efi_if_elevated(),
            tpm: tpm::read(),
            ci: native::integrity(),
            debugger: native::debugger(),
            dma: native::dma(),
            vgk,
            vgc,
        },
        flags,
    );
    if let Some(h) = &mut report.hvci {
        h.history = history::read();
    }
    report
}

fn row(id: &str, label: &str, value: impl Into<String>, status: Status, location: &str) -> Item {
    Item {
        id: id.into(),
        label: label.into(),
        status,
        observed_value: value.into(),
        check_location: matches!(status, Fail | Warn).then(|| location.into()),
        ..Default::default()
    }
}

fn issue(mut item: Item, tag: Tag, code: Option<&str>) -> Item {
    item.tag = Some(tag);
    item.related_code = code.map(str::to_owned);
    item
}

fn enabled(value: bool) -> &'static str {
    if value { "Enabled" } else { "Disabled" }
}

fn os_check(e: &Evidence) -> Item {
    let Ok(os) = &e.os else {
        return row(
            "os",
            "Windows",
            error(&e.os),
            Warn,
            "winver / msinfo32 > 系統類型",
        );
    };
    let good =
        os.major == 10 && os.build >= 19041 && os.workstation && matches!(os.arch, "x64" | "ARM64");
    let release = match (os.workstation, os.major, os.build) {
        (false, _, _) => "Server",
        (true, 10, 22000..) => "11",
        (true, 10, _) => "10",
        _ => "NT",
    };
    row(
        "os",
        "Windows",
        format!("{release} {} · Build {}", os.arch, os.build),
        if good { Pass } else { Fail },
        "Windows Update > Windows 10 2004+ / Windows 11 x64",
    )
}

fn error<T>(p: &Probe<T>) -> &str {
    p.as_ref()
        .err()
        .map(String::as_str)
        .unwrap_or("Unavailable")
}

fn firmware_check(e: &Evidence) -> Item {
    let firmware = match e.uefi {
        Ok(true) => "UEFI",
        Ok(false) => "Legacy BIOS",
        Err(ref why) => why,
    };
    let partition = match e.layout {
        Ok(Layout::Gpt) => "GPT",
        Ok(Layout::Mbr) => "MBR",
        Ok(Layout::Raw) => "RAW",
        Err(ref why) => why,
    };
    let value = format!("{firmware} / {partition}");
    let id = "firmware_gpt";
    let label = "UEFI / System GPT";
    if e.uefi == Ok(false) || matches!(e.layout, Ok(Layout::Mbr | Layout::Raw)) {
        return issue(
            row(
                id,
                label,
                value,
                Fail,
                "BIOS > UEFI 模式 / 系統碟 GPT 轉換條件（mbr2gpt）",
            ),
            Tag::LegacyBootMode,
            None,
        );
    }
    let status = if e.uefi.is_ok() && e.layout.is_ok() {
        Pass
    } else {
        Warn
    };
    row(
        id,
        label,
        value,
        status,
        "msinfo32 > BIOS 模式 / 磁碟管理 > 系統碟 > 磁碟區 > 磁碟分割樣式",
    )
}

fn secure_check(e: &Evidence) -> Item {
    let mut value = match &e.secure_boot {
        Ok(Some(on)) => enabled(*on).to_owned(),
        Ok(None) => "Registry key missing".into(),
        Err(why) => why.clone(),
    };
    if let Some(efi) = &e.efi {
        let status = match efi {
            Ok(b) => enabled(*b),
            Err(why) => why,
        };
        value.push_str(&format!(" · EFI {status}"));
    }
    let id = "secure_boot";
    let label = "Secure Boot";
    // Registry state is the primary signal. An explicit zero in either
    // source blocks readiness. Lack of access to the optional EFI variable
    // does not invalidate a valid system registry measurement.
    if matches!(e.secure_boot, Ok(None | Some(false))) || e.efi == Some(Ok(false)) {
        return issue(
            row(
                id,
                label,
                value,
                Fail,
                "BIOS > Boot/Security > 關閉 CSM、開啟 Secure Boot，Not Active 時核對 Restore Factory Keys",
            ),
            Tag::SecureBootOff,
            Some("VAN9003"),
        );
    }
    row(
        id,
        label,
        value,
        if e.secure_boot.is_ok() { Pass } else { Warn },
        "msinfo32 > 安全開機狀態 / SecureBoot\\State > UEFISecureBootEnabled",
    )
}

fn tpm_check(e: &Evidence) -> Item {
    let id = "tpm";
    let label = "TPM 2.0";
    let value = match &e.tpm {
        Ok(Tpm::V20) => return row(id, label, "2.0 · Context OK", Pass, ""),
        Ok(Tpm::V12) => "1.2",
        Ok(Tpm::Missing) => "TPM not found",
        Ok(Tpm::ServiceDisabled) => "TBS service disabled",
        Err(why) => {
            return row(
                id,
                label,
                why,
                Warn,
                "tpm.msc > 狀態 / services.msc > TPM Base Services",
            );
        }
    };
    let location = if e.tpm == Ok(Tpm::ServiceDisabled) {
        "services.msc > TPM Base Services > 啟動類型 / tpm.msc > 狀態"
    } else {
        "BIOS > Security/Peripherals > 開啟 Intel PTT / AMD fTPM"
    };
    issue(
        row(id, label, value, Fail, location),
        Tag::Tpm20Missing,
        Some("VAN9001"),
    )
}

const BCD: &str = "管理員 CMD > bcdedit /enum（testsigning / nointegritychecks / debug）";

fn ci_checks(e: &Evidence) -> [Item; 3] {
    let mut dse = row(
        "dse",
        "Driver signature enforcement",
        error(&e.ci),
        Warn,
        BCD,
    );
    let mut test = row("test_signing", "Test signing", error(&e.ci), Warn, BCD);
    let mut debug_ci = error(&e.ci);
    if let Ok(options) = e.ci {
        let enforced = options & CI_ENABLED != 0;
        let testing = options & TEST_SIGN != 0;
        dse = row(
            "dse",
            "Driver signature enforcement",
            format!("{} · CI 0x{options:08X}", enabled(enforced)),
            if enforced { Pass } else { Fail },
            BCD,
        );
        if !enforced {
            dse = issue(dse, Tag::DseOff, None);
        }
        test = row(
            "test_signing",
            "Test signing",
            enabled(testing),
            if testing { Fail } else { Pass },
            BCD,
        );
        if testing {
            test = issue(test, Tag::TestSigningOn, None);
        }
        debug_ci = enabled(options & CI_DEBUG != 0);
    }
    let debugger = match &e.debugger {
        Ok(b) => enabled(*b),
        Err(why) => why,
    };
    let debug_status = if e.ci.as_ref().is_ok_and(|v| v & CI_DEBUG != 0) || e.debugger == Ok(true) {
        Fail
    } else if e.ci.is_err() || e.debugger.is_err() {
        Warn
    } else {
        Pass
    };
    let mut debug = row(
        "kernel_debug",
        "Kernel debugger",
        format!("CI {debug_ci} · Kernel {debugger}"),
        debug_status,
        BCD,
    );
    if debug_status == Fail {
        debug = issue(debug, Tag::KernelDebugOn, None);
    }
    [dse, test, debug]
}

fn service_check(e: &Evidence) -> (Item, VanguardServiceState) {
    use Service::*;
    let parts = |svc: &Service| -> (String, String) {
        match svc {
            Missing => ("Not Installed".into(), "—".into()),
            Unknown(err) => (err.clone(), "Unknown".into()),
            Present { state, start } => (
                state.as_ref().copied().unwrap_or_else(|s| s).into(),
                start.as_ref().copied().unwrap_or_else(|s| s).into(),
            ),
        }
    };
    let (vgk_status, vgk_start_type) = parts(&e.vgk);
    let (vgc_status, vgc_start_type) = parts(&e.vgc);
    let services = [&e.vgk, &e.vgc];
    let installed = services.iter().any(|s| matches!(s, Present { .. }));
    let state = VanguardServiceState {
        vgk_status,
        vgk_start_type,
        vgc_status,
        vgc_start_type,
        installed,
    };
    let id = "vanguard";
    let label = "Vanguard";
    if services.iter().all(|s| matches!(s, Missing)) {
        return (row(id, label, "Not Installed", Info, ""), state);
    }
    let value = format!(
        "vgk {} / {} · vgc {} / {}",
        state.vgk_status, state.vgk_start_type, state.vgc_status, state.vgc_start_type
    );
    let disabled = services.iter().any(|s| {
        matches!(
            s,
            Present {
                start: Ok("Disabled"),
                ..
            }
        )
    });
    let complete = services.iter().all(|s| {
        matches!(
            s,
            Present {
                state: Ok(_),
                start: Ok(_)
            }
        )
    });
    let item = if disabled {
        issue(
            row(
                id,
                label,
                value,
                Fail,
                "services.msc > vgc 啟動類型 Automatic / vgk 驅動狀態",
            ),
            Tag::VanguardServiceBlocked,
            Some("VAN1067"),
        )
    } else {
        row(
            id,
            label,
            value,
            if complete { Pass } else { Warn },
            "services.msc > vgc / sc.exe query vgk > 服務狀態及存取權限",
        )
    };
    (item, state)
}

fn evaluate(e: &Evidence, flags: &PlatformFlags) -> ValorantReadinessReport {
    let [dse, test, debug] = ci_checks(e);
    let dma = match &e.dma {
        Ok(b) => enabled(*b),
        Err(why) => why,
    };
    let (service, vanguard_services) = service_check(e);
    let (hvci_item, hvci) = hvci::assess(e, flags);
    let checks = vec![
        os_check(e),
        firmware_check(e),
        secure_check(e),
        tpm_check(e),
        hvci_item,
        dse,
        test,
        debug,
        row("dma", "DMA Guard policy", dma, Info, ""),
        service,
    ];
    let blocker_count = checks.iter().filter(|c| c.status == Fail).count();
    let warning_count = checks.iter().filter(|c| c.status == Warn).count();
    let overall = match (blocker_count, warning_count) {
        (0, 0) => OverallReadiness::Ready,
        (0, _) => OverallReadiness::ReadyWithWarnings,
        _ => OverallReadiness::NotReady,
    };
    let tags = checks.iter().filter_map(|c| c.tag).collect();
    ValorantReadinessReport {
        overall,
        blocker_count,
        warning_count,
        checks,
        vanguard_services,
        hvci: Some(hvci),
        tags,
    }
}
